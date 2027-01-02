//! 端到端：在临时目录起一个真实 serve，用另一个 AGENT_CLI_X_HOME 作为客户端走完整链路。

use std::fs;
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_agent-cli-x");

struct Env {
    server_home: PathBuf,
    client_home: PathBuf,
    ws: PathBuf,
    listen: String,
    fp: String,
    _server: ServerGuard,
}

/// serve 进程守卫：无论 setup 中途断言失败还是测试结束都会结束进程并清理目录。
struct ServerGuard {
    child: Child,
    base: PathBuf,
}

impl Drop for ServerGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_dir_all(&self.base);
    }
}

fn run(home: &Path, args: &[&str]) -> Output {
    Command::new(BIN)
        .args(args)
        .env("AGENT_CLI_X_HOME", home)
        .env("AGENT_CLI_X_NO_UPDATE_CHECK", "1")
        // 测试不检查、不修改本机防火墙
        .env("AGENT_CLI_X_FIREWALL", "off")
        .stdin(Stdio::null())
        .output()
        .expect("运行 agent-cli-x 失败")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

/// serve 自己写的日志（全部文件拼接）。
fn serve_log(home: &Path) -> String {
    fs::read_dir(home.join("serve-logs"))
        .into_iter()
        .flatten()
        .filter_map(|e| fs::read_to_string(e.ok()?.path()).ok())
        .collect()
}

/// 给测试分配端口。不用系统临时端口（bind 0）：restart / stop 后 serve 会短暂释放端口再重新绑定，
/// 系统可能把它分给并行的其他测试，两个测试的 serve 就会串号。改为在临时端口范围之外，
/// 按进程号划出一段，本进程内按计数器依次取，跳过已被占用的端口。
fn free_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    const PER_PROCESS: u16 = 100;
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let base = 20000 + (std::process::id() % 100) as u16 * PER_PROCESS;
    loop {
        let n = NEXT.fetch_add(1, Ordering::SeqCst);
        assert!(n < PER_PROCESS, "测试端口用完");
        let port = base + n;
        if TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
}

fn setup() -> Env {
    setup_with(false)
}

/// `copy_bin` 为 true 时把二进制复制到临时目录再运行 serve（upgrade 测试会替换它）。
fn setup_with(copy_bin: bool) -> Env {
    setup_options(copy_bin, &[])
}

/// `replacements` 对生成的 config.toml 做文本替换（用于打开默认关闭的策略开关）。
fn setup_options(copy_bin: bool, replacements: &[(&str, &str)]) -> Env {
    setup_full(copy_bin, replacements, &[])
}

/// 时间戳不够唯一（macOS 只到微秒），并行测试再用计数器区分目录。
static NEXT_DIR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `serve_env` 为 serve 进程额外设置的环境变量。
fn setup_full(copy_bin: bool, replacements: &[(&str, &str)], serve_env: &[(&str, &str)]) -> Env {
    setup_instance(copy_bin, replacements, serve_env, false)
}

fn setup_instance(
    copy_bin: bool,
    replacements: &[(&str, &str)],
    serve_env: &[(&str, &str)],
    development: bool,
) -> Env {
    let base = std::env::temp_dir().join(format!(
        "agent-cli-x-e2e-{}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos(),
        NEXT_DIR.fetch_add(1, std::sync::atomic::Ordering::SeqCst)
    ));
    let server_home = base.join("server-home");
    let client_home = base.join("client-home");
    let ws = base.join("proj");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::create_dir_all(ws.join("secrets")).unwrap();
    fs::create_dir_all(&client_home).unwrap();
    fs::write(
        ws.join("src/main.rs"),
        "fn main() {\n    println!(\"hi\");\n}\n",
    )
    .unwrap();
    fs::write(ws.join("secrets/token.txt"), "TOP-SECRET").unwrap();
    fs::write(ws.join(".env"), "K=V").unwrap();
    fs::create_dir_all(ws.join("docs")).unwrap();
    fs::write(ws.join("docs/readme.md"), "ro").unwrap();
    fs::create_dir_all(ws.join("drafts")).unwrap();
    fs::write(ws.join("drafts/old.md"), "old").unwrap();

    let port = free_port();
    let listen = format!("127.0.0.1:{port}");
    let ws_arg = format!("proj={}", ws.display());
    let mut args = vec!["init", "--listen", &listen, "--workspace", &ws_arg];
    if development {
        args.push("--development");
    }
    let o = run(&server_home, &args);
    assert!(o.status.success(), "init 失败: {}", text(&o));
    if development {
        assert!(!text(&o).contains("peer add"));
        assert!(!text(&o).contains(&cfg_token(&server_home.join("config.toml"))));
    }

    // 追加目录黑名单
    let cfg_path = server_home.join("config.toml");
    let cfg = fs::read_to_string(&cfg_path).unwrap();
    let cfg = replacements.iter().fold(cfg, |cfg, (from, to)| {
        assert!(cfg.contains(from), "配置模板里没有 {from}");
        cfg.replacen(from, to, 1)
    });
    let cfg = cfg.replacen("deny_paths = [", "deny_paths = [\n  \"secrets\",", 1);
    // 预设只读规则（Windows 为整个 C 盘）会让临时目录里的工作区只读：
    // 用更具体的规则放开工作区（顺带验证“最具体规则优先”），docs 只读、drafts 只能读和新建
    let cfg = format!(
        "{cfg}\n[[policy.paths]]\npath = \"proj:\"\nallow = \"rcud\"\n\n\
         [[policy.paths]]\npath = \"proj:docs\"\nallow = \"r\"\n\n\
         [[policy.paths]]\npath = \"proj:drafts\"\nallow = \"rc\"\n"
    );
    fs::write(&cfg_path, cfg).unwrap();

    let server_bin = if copy_bin {
        let dir = base.join("bin");
        fs::create_dir_all(&dir).unwrap();
        let dst = dir.join(Path::new(BIN).file_name().unwrap());
        fs::copy(BIN, &dst).unwrap();
        dst
    } else {
        PathBuf::from(BIN)
    };
    // free_port 释放端口后到 serve 绑定前，并行的其他测试可能占用同一端口；这时连接检查会连到别人的
    // serve。以本进程写入日志的 `serving (pid N)` 作为就绪信号，绑定失败（进程退出）就换端口重试。
    let mut listen = listen;
    let (mut attempts, mut busy) = (0, 0);
    let child = loop {
        let child = Command::new(&server_bin)
            .args(["serve", "--foreground"])
            .env("AGENT_CLI_X_HOME", &server_home)
            .env("AGENT_CLI_X_NO_UPDATE_CHECK", "1")
            .env("AGENT_CLI_X_FIREWALL", "off")
            // CI 运行器本身可能在 systemd 下（带 INVOCATION_ID），强制用“自行拉起新进程”的重启方式
            .env("AGENT_CLI_X_RESTART", "spawn")
            .envs(serve_env.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        // Linux：刚复制的程序可能仍被并行测试 fork 出的子进程持有写句柄（ETXTBSY），稍后重试
        let mut child = match child {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && busy < 20 => {
                busy += 1;
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => panic!("cannot start serve: {e}"),
        };
        let ready = format!("serving (pid {})", child.id());
        let deadline = Instant::now() + Duration::from_secs(10);
        let started = loop {
            if serve_log(&server_home).contains(&ready) {
                break true;
            }
            if child.try_wait().unwrap().is_some() {
                break false;
            }
            if Instant::now() > deadline {
                let _ = child.kill();
                panic!("serve 未在 10 秒内启动: {}", serve_log(&server_home));
            }
            std::thread::sleep(Duration::from_millis(50));
        };
        if started {
            break child;
        }
        attempts += 1;
        assert!(attempts < 5, "serve 启动失败: {}", serve_log(&server_home));
        let new_listen = format!("127.0.0.1:{}", free_port());
        let cfg = fs::read_to_string(&cfg_path).unwrap().replacen(
            &format!("listen = \"{listen}\""),
            &format!("listen = \"{new_listen}\""),
            1,
        );
        fs::write(&cfg_path, cfg).unwrap();
        listen = new_listen;
    };
    let server = ServerGuard {
        child,
        base: base.clone(),
    };

    let token = cfg_token(&cfg_path);
    let fp = String::from_utf8(run(&server_home, &["fingerprint"]).stdout)
        .unwrap()
        .trim()
        .to_string();

    // 不带指纹：只显示指纹并以 106 退出，不登记
    let o = run(
        &client_home,
        &["peer", "add", "b", &listen, "--token", &token],
    );
    assert_eq!(o.status.code(), Some(106), "{}", text(&o));
    assert!(text(&o).contains(&fp));
    // 指纹错误：拒绝
    let o = run(
        &client_home,
        &[
            "peer",
            "add",
            "b",
            &listen,
            "--token",
            &token,
            "--fingerprint",
            "sha256:00",
        ],
    );
    assert_eq!(o.status.code(), Some(106));
    // 正确登记
    let o = run(
        &client_home,
        &[
            "peer",
            "add",
            "b",
            &listen,
            "--token",
            &token,
            "--fingerprint",
            &fp,
        ],
    );
    assert!(o.status.success(), "peer add 失败: {}", text(&o));

    Env {
        server_home,
        client_home,
        ws,
        listen,
        fp,
        _server: server,
    }
}

/// Run explicitly in an unlocked Windows user session. It only reads displayed
/// pixels; no focus changes, temporary UI windows, or existing serve upgrades.
#[cfg(windows)]
#[test]
#[ignore = "requires an unlocked interactive Windows desktop"]
fn native_desktop_roundtrip() {
    let env = setup_options(
        false,
        &[("desktop_capture = false", "desktop_capture = true")],
    );
    let c = &env.client_home;
    let o = run(c, &["desktop", "windows", "b", "--max", "1", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let page: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(page["windows"].as_array().unwrap().len() <= 1);
    assert!(o.stdout.len() < 2048);

    let out = c.join("native-preview.png");
    let o = run(
        c,
        &[
            "desktop",
            "screenshot",
            "b",
            "--region",
            "0,0,320,180",
            "--max-edge",
            "160",
            "--out",
            out.to_str().unwrap(),
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let meta: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(meta["width"], 160);
    assert_eq!(meta["height"], 90);
    assert_eq!(meta["scale_x"], 2.0);
    assert_eq!(meta["scale_y"], 2.0);
    assert!(meta["dpi"].is_null());
    assert!(Path::new(meta["path"].as_str().unwrap()).is_absolute());
    assert!(o.stdout.len() < 2048);
    let bytes = fs::read(&out).unwrap();
    assert!(bytes.len() <= 1024 * 1024);
    let mut decoder = png::Decoder::new(std::io::Cursor::new(&bytes))
        .read_info()
        .unwrap();
    let mut pixels = vec![0; decoder.output_buffer_size()];
    let frame = decoder.next_frame(&mut pixels).unwrap();
    assert_eq!((frame.width, frame.height), (160, 90));

    let o = run(
        c,
        &["desktop", "screenshot", "b", "--out", out.to_str().unwrap()],
    );
    assert_eq!(o.status.code(), Some(105), "{}", text(&o));
    assert_eq!(fs::read(out).unwrap(), bytes);

    let o = run(
        c,
        &["desktop", "screenshot", "b", "--max-edge", "160", "--json"],
    );
    assert!(o.status.success(), "{}", text(&o));
    let foreground: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let id = foreground["window"].as_str().unwrap();
    assert!(id.starts_with("0x"));
    assert!(foreground["dpi"].as_u64().unwrap() > 0);
    assert!(foreground["width"].as_u64().unwrap() <= 160);
    assert!(foreground["height"].as_u64().unwrap() <= 160);
    let o = run(
        c,
        &[
            "desktop",
            "screenshot",
            "b",
            "--window",
            id,
            "--max-edge",
            "160",
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let explicit: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(explicit["window"], id);

    let o = run(
        c,
        &[
            "desktop",
            "screenshot",
            "b",
            "--region",
            "0,0,320,180",
            "--full",
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let meta: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(meta["width"], 320);
    assert_eq!(meta["height"], 180);
    assert!(Path::new(meta["path"].as_str().unwrap()).starts_with(c.join("screenshots")));
}

fn cfg_token(p: &Path) -> String {
    let cfg = fs::read_to_string(p).unwrap();
    let line = cfg.lines().find(|l| l.starts_with("token")).unwrap();
    line.split('"').nth(1).unwrap().to_string()
}

#[test]
fn pairing_fallback_pins_identity_and_saves_only_working_address() {
    let env = setup();
    let home = &env.client_home;
    let token = cfg_token(&env.server_home.join("config.toml"));
    let offline = env.listen.replace("127.0.0.1", "127.0.0.2");
    let add = |addr: &str, fp: &str, secret: &str, fallback: &str| {
        run(
            home,
            &[
                "peer",
                "add",
                "multi",
                addr,
                "--token",
                secret,
                "--fingerprint",
                fp,
                "--fallback",
                fallback,
            ],
        )
    };
    let peers = home.join("peers.toml");
    let before = fs::read(&peers).unwrap();
    let wrong = format!("sha256:{}", "0".repeat(64));
    // 身份或授权错误必须原样返回，不应继续尝试不可达的下一个地址。
    for (fp, secret, code) in [(&wrong, &token, 106), (&env.fp, &wrong, 101)] {
        let o = add(&env.listen, fp, secret, "127.0.0.2");
        assert_eq!(o.status.code(), Some(code));
        assert!(!text(&o).contains(secret.as_str()));
        assert!(fs::read(&peers).unwrap() == before);
    }
    for invalid in [
        "hub://",
        "host",
        "127.0.0.1:99",
        "127.0.0.1,127.0.0.2,127.0.0.3,127.0.0.4",
    ] {
        assert_eq!(
            add(&env.listen, &env.fp, &token, invalid).status.code(),
            Some(110)
        );
    }
    let o = add(&offline, &env.fp, &token, "127.0.0.3");
    assert_eq!(o.status.code(), Some(100));
    assert!(fs::read(&peers).unwrap() == before);

    // 现场代理先接受 TCP，收到 ClientHello 后关闭。使用第二个回环地址模拟 TLS EOF。
    #[cfg(target_os = "linux")]
    let proxy = {
        let listener = TcpListener::bind(&offline).unwrap();
        listener.set_nonblocking(true).unwrap();
        std::thread::spawn(move || {
            use std::io::Read;
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok((mut stream, _)) = listener.accept() {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(2)))
                        .unwrap();
                    let mut data = [0u8; 4096];
                    assert!(stream.read(&mut data).unwrap() > 0);
                    assert_eq!(data[0], 0x16);
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("primary was not tried");
        })
    };
    let o = add(&offline, &env.fp, &token, "127.0.0.1");
    #[cfg(target_os = "linux")]
    proxy.join().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(!text(&o).contains(&token));
    assert!(text(&o).contains(&env.listen));
    assert!(!fs::read_to_string(peers).unwrap().contains(&offline));
    assert!(run(home, &["info", "multi"]).status.success());
}

#[test]
fn full_flow() {
    let env = setup();
    let c = &env.client_home;

    // info
    let o = run(c, &["info", "b", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("\"workspaces\""));

    // exec：输出与退出码透传
    let o = run(c, &["exec", "b", "echo", "hello-agent"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(String::from_utf8_lossy(&o.stdout).contains("hello-agent"));
    let o = run(c, &["exec", "b", "exit 7"]);
    assert_eq!(o.status.code(), Some(7), "{}", text(&o));

    // exec 中文输出不乱码
    let o = run(c, &["exec", "b", "echo 中文输出"]);
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("中文输出"),
        "{}",
        text(&o)
    );

    // exec 超时
    let sleep_cmd = if cfg!(windows) {
        "Start-Sleep -Seconds 30"
    } else {
        "sleep 30"
    };
    let started = Instant::now();
    let o = run(c, &["exec", "b", "--timeout", "2", sleep_cmd]);
    assert_eq!(o.status.code(), Some(104), "{}", text(&o));
    assert!(started.elapsed() < Duration::from_secs(20));

    // 黑名单命令
    let o = run(c, &["exec", "b", "git push --force origin main"]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));

    // 黑名单目录：read / ls / exec --cwd / write 都被拒绝
    assert_eq!(
        run(c, &["read", "b", "proj:secrets/token.txt"])
            .status
            .code(),
        Some(102)
    );
    assert_eq!(run(c, &["read", "b", "proj:.env"]).status.code(), Some(102));
    assert_eq!(
        run(c, &["exec", "b", "--cwd", "proj:secrets", "echo x"])
            .status
            .code(),
        Some(102)
    );
    assert_eq!(
        run(c, &["write", "b", "proj:secrets/new.txt", "--content", "x"])
            .status
            .code(),
        Some(102)
    );
    // 只读目录：可读、可作为 exec 工作目录，不可 write
    let o = run(c, &["read", "b", "proj:docs/readme.md"]);
    assert!(o.status.success(), "{}", text(&o));
    let o = run(c, &["exec", "b", "--cwd", "proj:docs", "echo x"]);
    assert!(o.status.success(), "{}", text(&o));
    for p in ["proj:docs/new.md", "proj:docs/readme.md"] {
        let o = run(c, &["write", "b", p, "--content", "x"]);
        assert_eq!(o.status.code(), Some(102), "{p}: {}", text(&o));
    }
    assert_eq!(
        fs::read_to_string(env.ws.join("docs/readme.md")).unwrap(),
        "ro"
    );
    let o = run(c, &["ls", "b", "proj:", "--depth", "3"]);
    assert!(o.status.success(), "{}", text(&o));
    let listing = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(listing.contains("src/main.rs"), "{listing}");
    assert!(
        !listing.contains("secrets"),
        "黑名单目录不应出现在 ls 中: {listing}"
    );
    assert!(!listing.contains(".env"), "{listing}");

    // 越界
    assert_eq!(run(c, &["read", "b", "proj:../x"]).status.code(), Some(102));

    // read
    let o = run(c, &["read", "b", "proj:src/main.rs", "--lines", "2:2"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "println!(\"hi\");"
    );

    // edit + rollback
    let o = run(
        c,
        &[
            "edit",
            "b",
            "proj:src/main.rs",
            "--old",
            "\"hi\"",
            "--new",
            "\"hello\"",
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    let op = v["op_id"].as_str().unwrap().to_string();
    assert!(fs::read_to_string(env.ws.join("src/main.rs"))
        .unwrap()
        .contains("\"hello\""));
    // 不唯一 / 不存在
    assert_eq!(
        run(
            c,
            &[
                "edit",
                "b",
                "proj:src/main.rs",
                "--old",
                "nothing-here",
                "--new",
                "x"
            ]
        )
        .status
        .code(),
        Some(105)
    );
    let o = run(c, &["rollback", "b", &op]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(fs::read_to_string(env.ws.join("src/main.rs"))
        .unwrap()
        .contains("\"hi\""));

    // write 新文件 + expect-sha 冲突 + rollback 删除新文件
    let o = run(
        c,
        &[
            "write",
            "b",
            "proj:out/new.txt",
            "--content",
            "abc",
            "--mkdir",
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(
        fs::read_to_string(env.ws.join("out/new.txt")).unwrap(),
        "abc"
    );
    let o = run(
        c,
        &[
            "write",
            "b",
            "proj:out/new.txt",
            "--content",
            "zzz",
            "--expect-sha",
            "deadbeef",
        ],
    );
    assert_eq!(o.status.code(), Some(105));
    run(c, &["rollback", "b", v["op_id"].as_str().unwrap()]);
    assert!(!env.ws.join("out/new.txt").exists());

    // 审计日志已写入
    let audit_dir = env.server_home.join("audit");
    let n = fs::read_dir(&audit_dir).unwrap().count();
    assert!(n >= 1);

    // token 错误
    let peers_path = c.join("peers.toml");
    let peers = fs::read_to_string(&peers_path).unwrap();
    let token = cfg_token(&env.server_home.join("config.toml"));
    fs::write(
        &peers_path,
        peers.replace(&token, "wrong-token-wrong-token"),
    )
    .unwrap();
    assert_eq!(run(c, &["info", "b"]).status.code(), Some(101));
}

/// 桌面版依赖的两个入口：`--token -` 从 stdin 读令牌；`rollback @local` 在被访问的机器上撤销改动。
#[test]
fn token_from_stdin_and_local_rollback() {
    let env = setup();
    let c = &env.client_home;
    let token = cfg_token(&env.server_home.join("config.toml"));
    let add = |stdin: &str| {
        let mut child = Command::new(BIN)
            .args(["peer", "add", "b", &env.listen, "--token", "-"])
            .args(["--fingerprint", &env.fp])
            .env("AGENT_CLI_X_HOME", c)
            .env("AGENT_CLI_X_NO_UPDATE_CHECK", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        std::io::Write::write_all(&mut child.stdin.take().unwrap(), stdin.as_bytes()).unwrap();
        child.wait_with_output().unwrap()
    };
    assert_eq!(add("\n").status.code(), Some(110));
    let o = add(&format!("{token}\n"));
    assert!(o.status.success(), "{}", text(&o));

    let o = run(c, &["write", "b", "made.txt", "--content", "x", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let op = json_of(&o)["op_id"].as_str().unwrap().to_string();
    assert!(env.ws.join("made.txt").exists());
    let o = run(&env.server_home, &["rollback", "@local", &op, "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(!env.ws.join("made.txt").exists());
}

/// `info` 说明访问关系：对端没登记本机、双向、令牌撤销后又变回单向。
#[test]
fn info_reports_reverse_access() {
    let env = setup();
    let (a, b) = (&env.client_home, &env.server_home);
    let reverse = || json_of(&run(a, &["info", "b", "--json"]))["reverse"].clone();
    // 调用方没有 init：没有反向访问可言，不出现该字段
    assert!(reverse().is_null());
    let listen = format!("127.0.0.1:{}", free_port());
    let o = run(a, &["init", "--name", "a", "--listen", &listen]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(reverse(), serde_json::json!({"access": false}));

    let v = json_of(&run(a, &["token", "add", "for-b", "--json"]));
    let fp = String::from_utf8(run(a, &["fingerprint"]).stdout).unwrap();
    // 本机 serve 没有运行，直接写入 B 的登记
    let mut peers = fs::read_to_string(b.join("peers.toml")).unwrap_or_default();
    peers.push_str(&format!(
        "\n[peers.a]\naddr = \"{listen}\"\ntoken = \"{}\"\nfingerprint = \"{}\"\n",
        v["token"].as_str().unwrap(),
        fp.trim()
    ));
    fs::write(b.join("peers.toml"), peers).unwrap();
    assert_eq!(
        reverse(),
        serde_json::json!({"access": true, "token": "for-b"})
    );
    let o = run(a, &["info", "b", "--json"]);
    assert!(!text(&o).contains("registered_caller"), "{}", text(&o));

    assert!(run(a, &["token", "remove", "for-b"]).status.success());
    assert_eq!(
        reverse(),
        serde_json::json!({"access": false, "registered": true})
    );
}

#[test]
fn peer_remarks() {
    let mut env = setup();
    let c = &env.client_home;
    let peers_path = c.join("peers.toml");
    let cached = || json_of(&run(c, &["peer", "list", "--json"]))[0].clone();
    assert!(cached().get("remark").is_none());
    let token = cfg_token(&env.server_home.join("config.toml"));
    let add = |extra: &[&str]| {
        let mut args = vec![
            "peer",
            "add",
            "b",
            &env.listen,
            "--token",
            &token,
            "--fingerprint",
            &env.fp,
        ];
        args.extend_from_slice(extra);
        run(c, &args)
    };
    let remark = "生产环境 🚀";
    let o = add(&["--remark", remark, "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(json_of(&o)["info"]["remark"], remark);
    assert_eq!(cached()["remark"], remark);
    assert!(text(&run(c, &["peer", "list"])).contains(remark));
    assert!(text(&run(c, &["info", "b"])).contains(remark));
    assert_eq!(json_of(&run(c, &["info", "b", "--json"]))["remark"], remark);
    assert!(text(&run(c, &["info", "@all"])).contains(remark));
    assert_eq!(
        json_of(&run(c, &["info", "@all", "--json"]))[0]["info"]["remark"],
        remark
    );
    // 重新登记、刷新 info、只更新连接信息均保留本地备注。
    assert!(add(&[]).status.success());
    assert!(run(c, &["peer", "set", "b", "--addr", &env.listen])
        .status
        .success());
    assert_eq!(cached()["remark"], remark);
    let o = run(c, &["peer", "set", "b", "--remark", "测试环境", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(json_of(&o)["updated"], "b");
    assert_eq!(cached()["remark"], "测试环境");
    // 非法输入不能写盘；旧配置仍可读取。
    let before = fs::read(&peers_path).unwrap();
    for invalid in ["a\nb".to_string(), "a\tb".to_string(), "🚀".repeat(301)] {
        for verb in ["set", "add"] {
            let o = if verb == "set" {
                run(c, &["peer", "set", "b", "--remark", &invalid])
            } else {
                add(&["--remark", &invalid])
            };
            assert_eq!(o.status.code(), Some(110), "{}", text(&o));
            assert_eq!(fs::read(&peers_path).unwrap(), before);
        }
    }
    assert!(!run(c, &["peer", "set", "b"]).status.success());
    assert_eq!(
        run(c, &["peer", "set", "missing", "--remark", "x"])
            .status
            .code(),
        Some(103)
    );
    // 修改备注不依赖联网，混合修改仍先校验连接且失败时不保存。
    env._server.child.kill().unwrap();
    env._server.child.wait().unwrap();
    let o = run(c, &["peer", "set", "b", "--remark", "离线服务器"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(cached()["remark"], "离线服务器");
    let before = fs::read(&peers_path).unwrap();
    let o = run(
        c,
        &[
            "peer",
            "set",
            "b",
            "--addr",
            &env.listen,
            "--remark",
            "不能保存",
        ],
    );
    assert_eq!(o.status.code(), Some(100), "{}", text(&o));
    assert_eq!(fs::read(&peers_path).unwrap(), before);
    let o = run(c, &["peer", "set", "b", "--remark", ""]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(cached().get("remark").is_none());
    assert!(!fs::read_to_string(peers_path).unwrap().contains("remark ="));
}

#[test]
fn identity_grep_transfer_jobs() {
    let env = setup();
    let c = &env.client_home;

    // 机器标识：init 生成短 ID，info / peer list 可见
    let who = run(&env.server_home, &["whoami", "--json"]);
    assert!(who.status.success(), "{}", text(&who));
    let who: serde_json::Value = serde_json::from_slice(&who.stdout).unwrap();
    let node_id = who["node_id"].as_str().unwrap().to_string();
    assert_eq!(node_id.len(), 6);
    let info: serde_json::Value =
        serde_json::from_slice(&run(c, &["info", "b", "--json"]).stdout).unwrap();
    assert_eq!(info["node_id"], node_id.as_str());
    let list = String::from_utf8_lossy(&run(c, &["peer", "list"]).stdout).to_string();
    assert!(list.contains(&node_id), "{list}");

    // peer add 时缓存了对端系统/架构/shell，peer list 无需联网即可给出
    let cached = |c: &Path| -> serde_json::Value {
        let list = json_of(&run(c, &["peer", "list", "--json"]));
        list.as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == "b")
            .cloned()
            .unwrap()
    };
    let b = cached(c);

    // peer list 模糊过滤：名称/IP/OS 不区分大小写子串，多词需同时命中，无匹配退出 1
    let os = info["os"].as_str().unwrap().to_uppercase();
    for q in [
        vec!["B"],
        vec!["127.0.0"],
        vec![os.as_str()],
        vec!["b", os.as_str()],
    ] {
        let mut args = vec!["peer", "list", "--json"];
        args.extend(q.iter().copied());
        let out = run(c, &args);
        assert!(out.status.success(), "{q:?}: {}", text(&out));
        let list = json_of(&out);
        assert!(
            list.as_array().unwrap().iter().any(|p| p["name"] == "b"),
            "{q:?}: {list}"
        );
    }
    let none = run(c, &["peer", "list", "no-such-peer-xyz"]);
    assert_eq!(none.status.code(), Some(1), "{}", text(&none));
    assert!(none.stdout.is_empty());
    assert!(String::from_utf8_lossy(&none.stderr).contains("No peer matches"));

    assert_eq!(b["os"], info["os"]);
    assert_eq!(b["arch"], info["arch"]);
    assert_eq!(b["shell"], info["shell"]);
    assert!(b["os"].is_string(), "{b}");

    // 旧版登记的对端没有这些字段：info 之后应自动补齐
    let peers_toml = c.join("peers.toml");
    let old: String = fs::read_to_string(&peers_toml)
        .unwrap()
        .lines()
        .filter(|l| !l.starts_with("os =") && !l.starts_with("arch =") && !l.starts_with("shell ="))
        .map(|l| format!("{l}\n"))
        .collect();
    fs::write(&peers_toml, old).unwrap();
    assert!(!fs::read_to_string(&peers_toml).unwrap().contains("os ="));
    assert!(run(c, &["info", "b"]).status.success());
    let t = fs::read_to_string(&peers_toml).unwrap();
    assert!(t.contains("os =") && t.contains("shell ="), "{t}");
    assert_eq!(cached(c)["os"], info["os"]);
    assert_eq!(cached(c)["shell"], info["shell"]);

    // grep：命中正常文件，跳过黑名单目录
    let o = run(c, &["grep", "b", "println", "proj:"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(String::from_utf8_lossy(&o.stdout).contains("proj:src/main.rs:2:"));
    let o = run(c, &["grep", "b", "TOP-SECRET", "proj:"]);
    assert_eq!(
        o.status.code(),
        Some(1),
        "黑名单内容不应被搜到: {}",
        text(&o)
    );
    let o = run(c, &["grep", "b", "-F", "(\"hi\")", "--glob", "*.rs"]);
    assert!(o.status.success(), "{}", text(&o));
    find_grep_modes_batch_edit(&env);
    agent_friendly_fs(&env);

    // put 目录（含排除）→ 远端；get 回本地
    let local = env.server_home.parent().unwrap().join("upload/site");
    fs::create_dir_all(local.join("sub")).unwrap();
    fs::create_dir_all(local.join("node_modules/x")).unwrap();
    fs::write(local.join("index.html"), "<h1>中文</h1>").unwrap();
    fs::write(local.join("sub/app.bin"), [0u8, 1, 2, 255]).unwrap();
    fs::write(local.join("node_modules/x/big.js"), "x").unwrap();
    let o = run(
        c,
        &[
            "put",
            "b",
            local.to_str().unwrap(),
            "proj:dist",
            "--exclude",
            "node_modules",
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["files"], 2);
    assert_eq!(
        fs::read(env.ws.join("dist/sub/app.bin")).unwrap(),
        [0u8, 1, 2, 255]
    );
    assert!(!env.ws.join("dist/node_modules").exists());
    // 目标已存在目录：放到其下
    let o = run(
        c,
        &[
            "put",
            "b",
            local.join("index.html").to_str().unwrap(),
            "proj:dist/sub",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert!(env.ws.join("dist/sub/index.html").is_file());
    // 黑名单目录不可写入
    let o = run(
        c,
        &[
            "put",
            "b",
            local.join("index.html").to_str().unwrap(),
            "proj:secrets/x.html",
        ],
    );
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    // 只读目录不可写入
    let o = run(
        c,
        &[
            "put",
            "b",
            local.join("index.html").to_str().unwrap(),
            "proj:docs",
        ],
    );
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    // get 目录
    let down = env.server_home.parent().unwrap().join("download");
    fs::create_dir_all(&down).unwrap();
    let o = run(c, &["get", "b", "proj:dist", down.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        fs::read_to_string(down.join("dist/index.html")).unwrap(),
        "<h1>中文</h1>"
    );
    // get 整个工作区时跳过黑名单
    let o = run(
        c,
        &["get", "b", "proj:", down.join("all").to_str().unwrap()],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert!(down.join("all/src/main.rs").is_file());
    assert!(!down.join("all/secrets").exists());
    assert!(!down.join("all/.env").exists());
    // put 的 rollback 撤销所有新建文件
    let op = v["op_id"].as_str().unwrap();
    assert!(run(c, &["rollback", "b", op]).status.success());
    assert!(!env.ws.join("dist/index.html").exists());
    // dist/sub 里还有第二次 put 的文件，非空目录保留；其余新建目录删除
    assert!(env.ws.join("dist/sub/index.html").is_file());
    assert!(!env.ws.join("dist/sub/app.bin").exists());
    // write --mkdir 新建的多级目录，rollback 时一并删除
    let o = run(
        c,
        &[
            "write",
            "b",
            "proj:new1/new2/f.txt",
            "--content",
            "x",
            "--mkdir",
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let w: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert!(run(c, &["rollback", "b", w["op_id"].as_str().unwrap()])
        .status
        .success());
    assert!(!env.ws.join("new1").exists());

    // CRUD：drafts 只允许读和新建
    let o = run(c, &["write", "b", "proj:drafts/new.md", "--content", "n"]);
    assert!(o.status.success(), "{}", text(&o));
    let o = run(c, &["write", "b", "proj:drafts/old.md", "--content", "x"]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    assert!(text(&o).contains("does not allow update"), "{}", text(&o));
    let o = run(c, &["rm", "b", "proj:drafts/old.md"]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    assert!(text(&o).contains("does not allow delete"), "{}", text(&o));
    assert!(env.ws.join("drafts/old.md").is_file());
    // 只读目录与硬性禁止目录都不能删除
    assert_eq!(
        run(c, &["rm", "b", "proj:docs/readme.md"]).status.code(),
        Some(102)
    );
    assert_eq!(
        run(c, &["rm", "b", "-r", "proj:secrets"]).status.code(),
        Some(102)
    );
    // 目录里有一项不可删除时整体拒绝，什么都不删
    let o = run(c, &["rm", "b", "-r", "proj:"]);
    assert_ne!(o.status.code(), Some(0), "{}", text(&o));
    fs::create_dir_all(env.ws.join("mix")).unwrap();
    fs::write(env.ws.join("mix/a.txt"), "a").unwrap();
    fs::write(env.ws.join("mix/.env"), "SECRET").unwrap();
    assert_eq!(
        run(c, &["rm", "b", "-r", "proj:mix"]).status.code(),
        Some(102)
    );
    assert!(env.ws.join("mix/a.txt").is_file());

    // rm：目录需要 -r；删除后可 rollback 完整恢复
    fs::create_dir_all(env.ws.join("trash/sub/empty")).unwrap();
    fs::write(env.ws.join("trash/a.txt"), "A").unwrap();
    fs::write(env.ws.join("trash/sub/b.txt"), "B").unwrap();
    let o = run(c, &["rm", "b", "proj:trash"]);
    assert_eq!(o.status.code(), Some(110), "{}", text(&o));
    let o = run(c, &["rm", "b", "-r", "proj:trash", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(v["files"], 2);
    assert_eq!(v["dirs"], 3);
    // 默认移入回收站；没有可用回收站的环境（如部分 CI）会退回备份方式，两者都能 rollback
    let method = v["method"].as_str().unwrap();
    assert!(method == "trash" || method == "backup", "{v}");
    if cfg!(windows) {
        assert_eq!(method, "trash", "{v}");
    }
    assert!(!env.ws.join("trash").exists());
    // macOS 废纸篓不支持自动还原（见 reference.md）：应明确报错，而不是假装成功
    if cfg!(target_os = "macos") && method == "trash" {
        let o = run(c, &["rollback", "b", v["op_id"].as_str().unwrap()]);
        assert!(!o.status.success(), "{}", text(&o));
        assert!(text(&o).contains("manually in Trash"), "{}", text(&o));
        fs::create_dir_all(env.ws.join("trash")).unwrap();
    } else {
        let o = run(c, &["rollback", "b", v["op_id"].as_str().unwrap()]);
        assert!(o.status.success(), "{}", text(&o));
        assert_eq!(fs::read_to_string(env.ws.join("trash/a.txt")).unwrap(), "A");
        assert_eq!(
            fs::read_to_string(env.ws.join("trash/sub/b.txt")).unwrap(),
            "B"
        );
        assert!(env.ws.join("trash/sub/empty").is_dir());
        // 回收站还原时原位置已有同名目录 → 冲突，不覆盖
        let o = run(c, &["rm", "b", "-r", "proj:trash/sub", "--json"]);
        assert!(o.status.success(), "{}", text(&o));
        let sub_op = json_of(&o)["op_id"].as_str().unwrap().to_string();
        fs::create_dir_all(env.ws.join("trash/sub")).unwrap();
        if json_of(&o)["method"] == "trash" {
            let o = run(c, &["rollback", "b", &sub_op]);
            assert_eq!(o.status.code(), Some(105), "{}", text(&o));
        }
        fs::remove_dir(env.ws.join("trash/sub")).unwrap();
        assert!(run(c, &["rollback", "b", &sub_op]).status.success());
        assert!(env.ws.join("trash/sub/b.txt").is_file());
    }
    // 彻底删除：不进回收站、不备份，没有 op_id
    let o = run(c, &["rm", "b", "-r", "--permanent", "proj:trash", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(v["method"], "permanent");
    assert!(v["op_id"].is_null(), "{v}");
    assert!(!env.ws.join("trash").exists());
    fs::create_dir_all(env.ws.join("trash")).unwrap();
    fs::write(env.ws.join("trash/a.txt"), "A").unwrap();
    // 删除单个文件
    let o = run(c, &["rm", "b", "--permanent", "proj:trash/a.txt"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("Permanently deleted"), "{}", text(&o));
    assert!(!env.ws.join("trash/a.txt").exists());
    assert_eq!(
        run(c, &["rm", "b", "proj:trash/a.txt"]).status.code(),
        Some(103)
    );

    // init --json 输出可解析
    let tmp_home = env.server_home.parent().unwrap().join("init-json-home");
    let o = Command::new(env!("CARGO_BIN_EXE_agent-cli-x"))
        .env("AGENT_CLI_X_HOME", &tmp_home)
        .env("AGENT_CLI_X_NO_UPDATE_CHECK", "1")
        .args(["init", "--name", "jsontest", "--json"])
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", text(&o));
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["node_name"], "jsontest");
    assert!(v["fingerprint"].as_str().unwrap().starts_with("sha256:"));

    // Windows PowerShell 的错误输出应为纯文本，而非 CLIXML
    if cfg!(windows) {
        let o = run(c, &["exec", "b", "Write-Error boom; exit 4"]);
        assert_eq!(o.status.code(), Some(4), "{}", text(&o));
        let all = text(&o);
        assert!(all.contains("boom") && !all.contains("CLIXML"), "{all}");
        // 传脚本用的环境变量不泄漏给用户命令
        let o = run(c, &["exec", "b", "\"[$env:AGENT_CLI_X_PS_SCRIPT]\""]);
        assert_eq!(text(&o).trim(), "[]", "{}", text(&o));
        // 预热 shell：工作目录、--env、上一条命令的状态不残留
        let o = run(
            c,
            &[
                "exec",
                "b",
                "$global:leak='x'; $env:LEAK2='y'; cd ..; exit 0",
            ],
        );
        assert!(o.status.success(), "{}", text(&o));
        let cmd = "\"$PWD|$([Environment]::CurrentDirectory)|$env:FOO|[$global:leak$env:LEAK2]\"";
        let o = run(c, &["exec", "b", "--env", "FOO=中文 'q'", cmd]);
        let out = text(&o);
        let parts: Vec<&str> = out.trim().split('|').collect();
        assert_eq!(parts.len(), 4, "{out}");
        assert_eq!(parts[0], parts[1], "{out}");
        assert!(parts[0].to_lowercase().ends_with("proj"), "{out}");
        assert_eq!(parts[2], "中文 'q'", "{out}");
        assert_eq!(parts[3], "[]", "{out}");
        let o = run(c, &["info", "b", "--json"]);
        let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
        // init 模板不写 prewarm_shells → 按内存自动决定，范围 1～2；空闲释放默认 600 秒
        let size = v["prewarm"]["size"].as_u64().unwrap_or(0);
        assert!((1..=2).contains(&size), "{}", text(&o));
        assert_eq!(v["prewarm"]["idle_secs"], 600, "{}", text(&o));
        assert_eq!(v["prewarm"]["auto"], true, "{}", text(&o));
    }

    // 后台任务：启动 → follow 拿到输出与退出码
    // pwsh 与 sh 都支持这段语法
    let quick = "echo job-out; exit 3";
    let o = run(c, &["exec", "b", "--detach", "--json", quick]);
    assert!(o.status.success(), "{}", text(&o));
    let id = serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    let o = run(c, &["job", "logs", "b", &id, "--follow"]);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    assert!(String::from_utf8_lossy(&o.stdout).contains("job-out"));
    // 长任务：kill
    let slow = if cfg!(windows) {
        "Start-Sleep -Seconds 60"
    } else {
        "sleep 60"
    };
    let o = run(c, &["exec", "b", "--detach", "--json", slow]);
    let id2 = serde_json::from_slice::<serde_json::Value>(&o.stdout).unwrap()["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    let o = run(c, &["job", "logs", "b", &id2]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(run(c, &["job", "kill", "b", &id2]).status.success());
    // kill 返回时任务已结束，紧接着查看即为 killed
    let o = run(c, &["job", "logs", "b", &id2, "--json"]);
    assert_eq!(json_of(&o)["status"], "killed");
    assert_eq!(o.status.code(), Some(137), "{}", text(&o));
    let started = Instant::now();
    let o = run(c, &["job", "logs", "b", &id2, "--follow"]);
    assert_eq!(o.status.code(), Some(137), "{}", text(&o));
    assert!(started.elapsed() < Duration::from_secs(20));
    let list = String::from_utf8_lossy(&run(c, &["job", "list", "b"]).stdout).to_string();
    assert!(list.contains(&id) && list.contains("killed"), "{list}");
}

/// find / grep 上下文与文件模式 / edit --edits（复用 identity_grep_transfer_jobs 的环境，少起一个 serve）。
fn find_grep_modes_batch_edit(env: &Env) {
    let c = &env.client_home;
    let stdout = |o: &Output| String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n");
    fs::create_dir_all(env.ws.join("lib/deep")).unwrap();
    fs::write(
        env.ws.join("lib/a.rs"),
        "a1\nhit one\na3\na4\na5\nhit two\n",
    )
    .unwrap();
    fs::write(env.ws.join("lib/deep/b.rs"), "hit three\n").unwrap();
    fs::write(env.ws.join("lib/c.txt"), "hit four\n").unwrap();

    // find：不含 / 的模式匹配任意层级，黑名单目录不出现，无结果返回 1
    let o = run(c, &["find", "b", "*.rs", "proj:lib"]);
    assert!(o.status.success(), "{}", text(&o));
    let out = stdout(&o);
    assert!(out.contains("proj:lib/a.rs\n"), "{out}");
    assert!(out.contains("proj:lib/deep/b.rs\n"), "{out}");
    assert!(!out.contains("c.txt"), "{out}");
    let o = run(c, &["find", "b", "lib/*.rs"]);
    assert_eq!(stdout(&o), "proj:lib/a.rs\n", "{}", text(&o));
    assert_eq!(run(c, &["find", "b", "token.txt"]).status.code(), Some(1));
    let o = run(c, &["find", "b", "*", "proj:lib", "--max", "1"]);
    assert_eq!(stdout(&o).lines().count(), 1);
    assert!(text(&o).contains("showing 1 of 3 files"), "{}", text(&o));

    // grep -C：上下文行用 `-`，不连续的块之间 `--`
    let o = run(c, &["grep", "b", "hit", "proj:lib/a.rs", "-C", "1"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        stdout(&o),
        "proj:lib/a.rs-1-a1\nproj:lib/a.rs:2:hit one\nproj:lib/a.rs-3-a3\n--\n\
         proj:lib/a.rs-5-a5\nproj:lib/a.rs:6:hit two\n"
    );
    // -l / -c
    let o = run(c, &["grep", "b", "hit", "proj:lib", "-l"]);
    assert_eq!(
        stdout(&o),
        "proj:lib/a.rs\nproj:lib/c.txt\nproj:lib/deep/b.rs\n"
    );
    let o = run(c, &["grep", "b", "hit", "proj:lib", "-c", "--glob", "*.rs"]);
    assert_eq!(stdout(&o), "proj:lib/a.rs:2\nproj:lib/deep/b.rs:1\n");
    // 截断时给出 --offset，按提示继续能拿到剩余结果
    let o = run(c, &["grep", "b", "hit", "proj:lib", "--max", "2"]);
    assert_eq!(stdout(&o).lines().count(), 2);
    assert!(text(&o).contains("--offset 2"), "{}", text(&o));
    let o = run(c, &["grep", "b", "hit", "proj:lib", "--offset", "2"]);
    assert_eq!(
        stdout(&o),
        "proj:lib/c.txt:1:hit four\nproj:lib/deep/b.rs:1:hit three\n"
    );

    // edit --edits：多处多行修改一次完成；任一项失败则整体不写入
    let edits = env.ws.parent().unwrap().join("edits.json");
    fs::write(
        &edits,
        r#"[{"old": "a1\nhit one", "new": "A1\nHIT"}, {"old_string": "a", "new_string": "Z", "replace_all": true}]"#,
    )
    .unwrap();
    let e = edits.to_str().unwrap();
    let o = run(c, &["edit", "b", "proj:lib/a.rs", "--edits", e]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("4 replacements"), "{}", text(&o));
    assert_eq!(
        fs::read_to_string(env.ws.join("lib/a.rs")).unwrap(),
        "A1\nHIT\nZ3\nZ4\nZ5\nhit two\n"
    );
    fs::write(
        &edits,
        r#"[{"old": "HIT", "new": "x"}, {"old": "missing", "new": "y"}]"#,
    )
    .unwrap();
    let o = run(c, &["edit", "b", "proj:lib/a.rs", "--edits", e]);
    assert_eq!(o.status.code(), Some(105), "{}", text(&o));
    assert!(text(&o).contains("edit #2 of 2"), "{}", text(&o));
    assert!(fs::read_to_string(env.ws.join("lib/a.rs"))
        .unwrap()
        .contains("HIT"));
    fs::write(&edits, r#"{"old": "a"}"#).unwrap();
    let o = run(c, &["edit", "b", "proj:lib/a.rs", "--edits", e]);
    assert_eq!(o.status.code(), Some(110), "{}", text(&o));
    // stdin
    let mut child = Command::new(BIN)
        .args(["edit", "b", "proj:lib/a.rs", "--edits", "-"])
        .env("AGENT_CLI_X_HOME", c)
        .env("AGENT_CLI_X_NO_UPDATE_CHECK", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    use std::io::Write as _;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(br#"[{"old": "hit two", "new": "done"}]"#)
        .unwrap();
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success(), "{}", text(&o));
    assert!(fs::read_to_string(env.ws.join("lib/a.rs"))
        .unwrap()
        .ends_with("done\n"));
}

/// 减少 AI 往返的文件能力：write 自动建父目录、edit 容错匹配、多文件 read、图片 read、同文件并发 edit 串行。
fn agent_friendly_fs(env: &Env) {
    let c = &env.client_home;
    let stdout = |o: &Output| String::from_utf8_lossy(&o.stdout).replace("\r\n", "\n");

    // write：父目录不存在时直接创建，不再需要 --mkdir
    let o = run(c, &["write", "b", "proj:af/deep/new.txt", "--content", "x"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        fs::read_to_string(env.ws.join("af/deep/new.txt")).unwrap(),
        "x"
    );

    // edit：精确匹配失败时忽略行尾空白 / 弯引号差异，只替换命中段
    fs::write(
        env.ws.join("af/q.rs"),
        "let s = \u{201C}a\u{201D};   \nnext\n",
    )
    .unwrap();
    let o = run(
        c,
        &[
            "edit",
            "b",
            "proj:af/q.rs",
            "--old",
            "s = \"a\";",
            "--new",
            "s = 1;",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("matched after ignoring"), "{}", text(&o));
    assert_eq!(
        fs::read_to_string(env.ws.join("af/q.rs")).unwrap(),
        "let s = 1;   \nnext\n"
    );
    let v = json_of(&run(
        c,
        &[
            "edit",
            "b",
            "proj:af/q.rs",
            "--old",
            "next",
            "--new",
            "n",
            "--json",
        ],
    ));
    assert!(v.get("fuzzy").is_none(), "{v}");

    // read 多个文件：逐个加标题，path#范围，缺失文件不影响其余文件但退出码非 0
    fs::write(env.ws.join("af/r1.txt"), "one\n").unwrap();
    fs::write(env.ws.join("af/r2.txt"), "l1\nl2\nl3").unwrap();
    let o = run(
        c,
        &[
            "read",
            "b",
            "proj:af/r1.txt",
            "proj:af/r2.txt#2:3",
            "proj:af/none.txt",
        ],
    );
    assert_eq!(o.status.code(), Some(103), "{}", text(&o));
    assert_eq!(
        stdout(&o),
        "==> proj:af/r1.txt <==\none\n==> proj:af/r2.txt <==\nl2\nl3\n"
    );
    let v = json_of(&run(
        c,
        &["read", "b", "proj:af/r1.txt", "proj:af/r2.txt", "--json"],
    ));
    assert_eq!(v["files"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(v["files"][1]["content"], "l1\nl2\nl3");

    // read 图片：下载到本地临时目录并给出路径
    let png = [0x89u8, b'P', b'N', b'G', 0, 1, 2, 3];
    fs::write(env.ws.join("af/pic.png"), png).unwrap();
    let v = json_of(&run(c, &["read", "b", "proj:af/pic.png", "--json"]));
    let local = v["image"].as_str().unwrap_or_else(|| panic!("{v}"));
    assert_eq!(fs::read(local).unwrap(), png);
    // 其它二进制文件：报错里给出 get 命令
    fs::write(env.ws.join("af/blob.bin"), [0u8, 1, 2]).unwrap();
    let o = run(c, &["read", "b", "proj:af/blob.bin"]);
    assert!(text(&o).contains("agent-cli-x get"), "{}", text(&o));
    // 不含 NUL 的小二进制文件同样识别为二进制，不输出乱码
    let nonul: Vec<u8> = (1u8..=255).cycle().take(100).collect();
    fs::write(env.ws.join("af/nonul.bin"), nonul).unwrap();
    let o = run(c, &["read", "b", "proj:af/nonul.bin"]);
    assert_eq!(o.status.code(), Some(110), "{}", text(&o));
    assert!(o.stdout.is_empty());

    // 同一文件并发 edit：全部成功且互不覆盖
    let body: String = (0..8).map(|i| format!("line{i}\n")).collect();
    fs::write(env.ws.join("af/race.txt"), &body).unwrap();
    let handles: Vec<_> = (0..8)
        .map(|i| {
            let c = c.clone();
            std::thread::spawn(move || {
                let (old, new) = (format!("line{i}\n"), format!("LINE{i}\n"));
                run(
                    &c,
                    &[
                        "edit",
                        "b",
                        "proj:af/race.txt",
                        "--old",
                        &old,
                        "--new",
                        &new,
                    ],
                )
            })
        })
        .collect();
    for h in handles {
        let o = h.join().unwrap();
        assert!(o.status.success(), "{}", text(&o));
    }
    let want: String = (0..8).map(|i| format!("LINE{i}\n")).collect();
    assert_eq!(
        fs::read_to_string(env.ws.join("af/race.txt")).unwrap(),
        want
    );
}

fn json_of(o: &Output) -> serde_json::Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| panic!("不是 JSON（{e}）: {}", text(o)))
}

/// 反复执行直到退出码符合预期（等待 serve 热加载 token，最多 10 秒）。
fn wait_code(home: &Path, args: &[&str], want: i32) -> Output {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let o = run(home, args);
        if o.status.code() == Some(want) || Instant::now() > deadline {
            return o;
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// 一次性授权：未 init 时 `token add --code` 自动初始化，并提示启动 serve。
#[test]
fn token_add_auto_init() {
    let home = std::env::temp_dir().join(format!(
        "agent-cli-x-e2e-autoinit-{}-{}",
        std::process::id(),
        free_port()
    ));
    let _ = fs::remove_dir_all(&home);
    assert!(!run(&home, &["init", "--development"]).status.success());
    assert!(!home.join("config.toml").exists());
    let o = run(&home, &["token", "add", "guest", "--code", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(v["initialized"], true, "{v}");
    assert!(v.get("restricted").is_none());
    assert!(
        !run(&home, &["token", "add", "auto", "--preset", "developer"])
            .status
            .success()
    );
    assert!(
        v["pair_command"].as_str().unwrap().contains(":47821 "),
        "{v}"
    );
    assert!(home.join("config.toml").exists());
    // 已初始化后不再重复 init
    let o = run(&home, &["token", "add", "guest2"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(!text(&o).contains("Not initialized"), "{}", text(&o));
    // 默认端口上可能有本机真实 serve，serve 提示只在端口未监听时检查
    if TcpStream::connect_timeout(&"127.0.0.1:47821".parse().unwrap(), Duration::from_secs(1))
        .is_err()
    {
        assert!(text(&o).contains("agent-cli-x serve"), "{}", text(&o));
    }
    let _ = fs::remove_dir_all(&home);
}

#[test]
fn tokens_multi_peer_doctor() {
    let env = setup();
    let c = &env.client_home;
    let s = &env.server_home;

    // 配对命令
    let o = run(s, &["whoami", "--pair"]);
    assert!(text(&o).contains("peer add"), "{}", text(&o));

    // 为调用方签发 token，用它登记第二个对端名
    let o = run(s, &["token", "add", "caller1", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    let tok = v["token"].as_str().unwrap().to_string();
    assert!(v["expires"].is_string());
    // Simulate a legacy permanent pairing; keep it valid across code expiry.
    let legacy = s.join("tokens.toml");
    let data = fs::read_to_string(&legacy).unwrap();
    fs::write(
        &legacy,
        data.lines()
            .filter(|l| !l.starts_with("expires"))
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    // serve 在运行、已 init：不带提示字段
    assert!(v["serve"].is_null() && v["initialized"].is_null(), "{v}");
    assert_eq!(
        run(s, &["token", "add", "caller1"]).status.code(),
        Some(105)
    );
    let o = run(
        c,
        &[
            "peer",
            "add",
            "b2",
            &env.listen,
            "--token",
            &tok,
            "--fingerprint",
            &env.fp,
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let o = run(c, &["exec", "b2", "echo via-caller1"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(run(c, &["info", "b2"]).status.success());
    assert!(run(c, &["exec", "b", "echo via-default"]).status.success());
    // 审计日志记录调用方名称
    let audit_dir = s.join("audit");
    let audit: String = fs::read_dir(&audit_dir)
        .unwrap()
        .flatten()
        .map(|e| fs::read_to_string(e.path()).unwrap())
        .collect();
    assert!(audit.contains("\"caller\":\"caller1\""), "{audit}");
    assert!(audit.contains("\"caller\":\"default\""), "{audit}");
    let pairs: Vec<_> = audit
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|v| v["op"] == "pair" && v["caller"] == "caller1")
        .collect();
    assert_eq!(pairs.len(), 1, "info 探测不能重复记录配对");
    assert_eq!(pairs[0]["ip"], "127.0.0.1");
    assert!(pairs[0]["detail"]["hostname"].is_string());

    // 多对端 exec：并行执行、分组输出
    let o = run(c, &["exec", "b,b2", "echo multi-ok"]);
    assert!(o.status.success(), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert!(
        out.contains("===== b ·") && out.contains("===== b2 ·"),
        "{out}"
    );
    assert_eq!(out.matches("multi-ok").count(), 2, "{out}");
    let o = run(c, &["exec", "@all", "exit 3"]);
    assert_eq!(o.status.code(), Some(3), "{}", text(&o));
    let o = run(c, &["exec", "@all", "--json", "echo j"]);
    let v = json_of(&o);
    assert_eq!(v["results"].as_array().unwrap().len(), 2, "{v}");
    assert_eq!(
        run(c, &["exec", "b,nope", "echo x"]).status.code(),
        Some(109)
    );
    assert_eq!(run(c, &["read", "b,b2", "proj:x"]).status.code(), Some(110));
    let o = run(c, &["info", "@all"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("online"),
        "{}",
        text(&o)
    );

    // Reject lifetimes over 90 days and require --code for explicit TTLs.
    assert!(!run(s, &["token", "add", "tmp", "--code", "--ttl", "91d"])
        .status
        .success());
    assert!(!run(s, &["token", "add", "tmp", "--ttl", "8h"])
        .status
        .success());
    let o = run(
        s,
        &["token", "add", "tmp", "--code", "--ttl", "8h", "--json"],
    );
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    assert!(v["expires"].as_str().unwrap().ends_with('Z'), "{v}");
    let code = v["token"].as_str().unwrap().to_string();
    let o = run(
        c,
        &[
            "peer",
            "add",
            "b3",
            &env.listen,
            "--token",
            &code,
            "--fingerprint",
            &env.fp,
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert!(run(c, &["exec", "b3", "echo via-code"]).status.success());
    let list = json_of(&run(s, &["token", "list", "--json"]));
    let item = list
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["name"] == "tmp")
        .cloned()
        .unwrap();
    assert_eq!(item["expired"], false, "{list}");
    // 改写到期时间模拟过期（serve 热加载 tokens.toml）
    let tp = s.join("tokens.toml");
    let t = fs::read_to_string(&tp).unwrap();
    let t: String = t
        .lines()
        .map(|l| {
            if l.starts_with("expires") {
                "expires = 1".to_string()
            } else {
                l.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(&tp, t).unwrap();
    let o = wait_code(c, &["info", "b3"], 101);
    assert_eq!(o.status.code(), Some(101), "{}", text(&o));
    assert!(text(&o).contains("token rotate tmp"), "{}", text(&o));
    let o = run(s, &["token", "rotate", "tmp", "--json"]);
    assert!(json_of(&o)["expires"].is_string(), "{}", text(&o));
    assert_eq!(
        run(s, &["token", "rotate", "caller1", "--ttl", "4h"])
            .status
            .code(),
        Some(110)
    );

    // 吊销后几秒内失效，另一个 token 不受影响
    assert!(run(s, &["token", "remove", "caller1"]).status.success());
    let o = wait_code(c, &["info", "b2"], 101);
    assert_eq!(o.status.code(), Some(101), "{}", text(&o));
    assert!(run(c, &["info", "b"]).status.success());

    // 自检：本机服务正常
    let o = run(s, &["doctor", "--json", "--no-peers"]);
    let v = json_of(&o);
    let svc = v["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["check"] == "local serve")
        .cloned()
        .unwrap_or_default();
    assert_eq!(svc["status"], "ok", "{v}");
    // 客户端视角检查对端
    let o = run(c, &["doctor", "--json"]);
    assert!(text(&o).contains("peer b"), "{}", text(&o));

    // serve 日志落盘
    let logs: Vec<_> = fs::read_dir(s.join("serve-logs"))
        .unwrap()
        .flatten()
        .collect();
    assert!(!logs.is_empty());
    let log = fs::read_to_string(logs[0].path()).unwrap();
    assert!(log.contains("serving"), "{log}");

    // 更换默认 token：旧的立即作废
    assert!(run(s, &["token", "rotate", "default"]).status.success());
    let o = wait_code(c, &["info", "b"], 101);
    assert_eq!(o.status.code(), Some(101), "{}", text(&o));
}

fn kill_pid(pid: u64) {
    let pid = pid.to_string();
    if cfg!(windows) {
        let _ = Command::new("taskkill").args(["/PID", &pid, "/F"]).output();
    } else {
        let _ = Command::new("kill").args(["-9", &pid]).output();
    }
}

#[test]
fn upgrade_restarts_server() {
    let env = setup_with(true);
    let c = &env.client_home;
    let pid0 = json_of(&run(c, &["info", "b", "--json"]))["pid"]
        .as_u64()
        .unwrap();

    // 后台任务由独立的执行进程托管：升级不需要 --force，任务跨重启继续运行
    let slow = if cfg!(windows) {
        "echo before-upgrade; Start-Sleep -Seconds 60"
    } else {
        "echo before-upgrade; sleep 60"
    };
    let o = run(c, &["exec", "b", "--detach", "--json", slow]);
    let id = json_of(&o)["job_id"].as_str().unwrap().to_string();
    let v = json_of(&run(c, &["info", "b", "--json"]));
    assert_eq!(v["running_jobs"], 1, "{v}");
    assert_eq!(v["jobs_survive_restart"], true, "{v}");

    // 升级：替换二进制并以新进程重新上线
    let o = run(c, &["upgrade", "b", "--json"]);
    let v = json_of(&o);
    assert!(o.status.success(), "{v}");
    assert_eq!(v["results"][0]["kept_jobs"], 1, "{v}");
    assert_eq!(v["results"][0]["interrupted_jobs"], 0, "{v}");
    let pid1 = json_of(&run(c, &["info", "b", "--json"]))["pid"]
        .as_u64()
        .unwrap();
    let _guard = PidGuard(std::cell::Cell::new(pid1));
    assert_ne!(pid0, pid1);
    assert_eq!(v["results"][0]["new_version"], env!("CARGO_PKG_VERSION"));

    // 新进程仍能看到、读取并终止升级前启动的任务
    let o = run(c, &["job", "logs", "b", &id]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("before-upgrade"), "{}", text(&o));
    assert!(text(&o).contains("still running"), "{}", text(&o));
    assert!(run(c, &["job", "kill", "b", &id]).status.success());
    let o = run(c, &["job", "logs", "b", &id]);
    assert_eq!(o.status.code(), Some(137), "{}", text(&o));

    // restart 同样保留任务
    let o = run(c, &["exec", "b", "--detach", "--json", slow]);
    let id = json_of(&o)["job_id"].as_str().unwrap().to_string();
    let o = run(c, &["restart", "b"]);
    assert!(
        text(&o).contains("1 background jobs still running"),
        "{}",
        text(&o)
    );
    let pid2 = json_of(&run(c, &["info", "b", "--json"]))["pid"]
        .as_u64()
        .unwrap();
    _guard.0.set(pid2);
    let o = run(c, &["job", "logs", "b", &id]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));

    // 执行进程被杀（机器重启等）：任务显示为 lost
    let meta = env.server_home.join("jobs").join(&id).join("meta.json");
    let m: serde_json::Value = serde_json::from_slice(&fs::read(meta).unwrap()).unwrap();
    kill_pid(m["runner_pid"].as_u64().unwrap());
    kill_pid(m["pid"].as_u64().unwrap());
    let o = wait_code(c, &["job", "logs", "b", &id, "--json"], 1);
    assert_eq!(json_of(&o)["status"], "lost");
    assert!(json_of(&o)["exit_code"].is_null());
    assert_eq!(o.status.code(), Some(1), "{}", text(&o));
    assert!(text(&o).contains("job process is gone"), "{}", text(&o));
    assert_eq!(
        json_of(&run(c, &["info", "b", "--json"]))["running_jobs"],
        0
    );
}

#[test]
fn cp_purge_script_info() {
    let env = setup();
    let c = &env.client_home;

    // info 报告 exec 身份与能力
    let o = run(c, &["info", "b", "--json"]);
    let v = json_of(&o);
    assert!(
        v["exec_user"].as_str().is_some_and(|u| !u.is_empty()),
        "{v}"
    );
    assert!(v["exec_elevated"].is_boolean(), "{v}");
    let feats: Vec<&str> = v["features"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x.as_str())
        .collect();
    assert!(
        feats.contains(&"put_stream") && feats.contains(&"purge"),
        "{v}"
    );
    assert!(text(&run(c, &["info", "b"])).contains("exec identity"));

    // peer list：缓存缺系统信息时自动联网补全
    let peers = c.join("peers.toml");
    let t = fs::read_to_string(&peers).unwrap();
    let stripped: String = t
        .lines()
        .filter(|l| !l.starts_with("os =") && !l.starts_with("shell ="))
        .map(|l| format!("{l}\n"))
        .collect();
    fs::write(&peers, stripped).unwrap();
    let o = run(c, &["peer", "list"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("fetched system info for"), "{}", text(&o));
    assert!(fs::read_to_string(&peers).unwrap().contains("os ="));
    // 已补全后不再联网
    assert!(!text(&run(c, &["peer", "list"])).contains("fetched system info for"));

    // cp：对端之间直接中转（这里源和目标是同一台，同样走 get → put 流）
    fs::create_dir_all(env.ws.join("pkg/sub")).unwrap();
    fs::write(env.ws.join("pkg/a.bin"), vec![7u8; 300_000]).unwrap();
    fs::write(env.ws.join("pkg/sub/b.txt"), "B").unwrap();
    fs::write(env.ws.join("pkg/skip.log"), "x").unwrap();
    fs::create_dir_all(env.ws.join("out")).unwrap();
    let o = run(
        c,
        &[
            "cp",
            "b",
            "proj:pkg",
            "b",
            "proj:out",
            "--exclude",
            "*.log",
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(v["via"], "relay", "{v}");
    assert_eq!(v["files"], 2, "{v}");
    assert_eq!(v["dest"], "proj:out/pkg", "{v}");
    assert_eq!(
        fs::read(env.ws.join("out/pkg/a.bin")).unwrap().len(),
        300_000
    );
    assert_eq!(
        fs::read_to_string(env.ws.join("out/pkg/sub/b.txt")).unwrap(),
        "B"
    );
    assert!(!env.ws.join("out/pkg/skip.log").exists());
    // cp 的结果可以 rollback
    let o = run(c, &["rollback", "b", v["op_id"].as_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(!env.ws.join("out/pkg").exists());
    // 单个文件改名复制
    let o = run(c, &["cp", "b", "proj:pkg/sub/b.txt", "b", "proj:out/c.txt"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("Copied 1 files"), "{}", text(&o));
    assert_eq!(fs::read_to_string(env.ws.join("out/c.txt")).unwrap(), "B");
    // 目标只读：由目标端拒绝（102）
    let o = run(c, &["cp", "b", "proj:pkg", "b", "proj:docs"]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    assert!(!env.ws.join("docs/pkg").exists());
    // 大文件中途被目标端拒绝：中转方应尽快停止发送，并拿到目标端的错误
    fs::create_dir_all(env.ws.join("big")).unwrap();
    fs::write(env.ws.join("big/x.bin"), vec![1u8; 64 << 20]).unwrap();
    let t = Instant::now();
    let o = run(c, &["cp", "b", "proj:big", "b", "proj:docs"]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
    fs::remove_dir_all(env.ws.join("big")).unwrap();
    // 源不存在（103）/ 源在黑名单（102）
    let o = run(c, &["cp", "b", "proj:nope", "b", "proj:out"]);
    assert_eq!(o.status.code(), Some(103), "{}", text(&o));
    let o = run(c, &["cp", "b", "proj:secrets", "b", "proj:out"]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));

    // purge：rm 进回收站后彻底清除，之后无法 rollback
    let o = run(c, &["rm", "b", "-r", "proj:pkg", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let rm = json_of(&o);
    let op = rm["op_id"].as_str().unwrap().to_string();
    if cfg!(target_os = "macos") && rm["method"] == "trash" {
        let o = run(c, &["purge", "b", &op]);
        assert!(!o.status.success(), "{}", text(&o));
        assert!(text(&o).contains("manually in Trash"), "{}", text(&o));
    } else {
        let o = run(c, &["purge", "b", &op, "--json"]);
        assert!(o.status.success(), "{}", text(&o));
        let v = json_of(&o);
        if rm["method"] == "trash" {
            assert_eq!(v["files"][0]["action"], "purged", "{v}");
        } else {
            assert!(v["backups"].as_u64().unwrap() >= 2, "{v}");
        }
        assert_eq!(
            run(c, &["rollback", "b", &op]).status.code(),
            Some(103),
            "purge 后不应能 rollback"
        );
        assert_eq!(run(c, &["purge", "b", &op]).status.code(), Some(103));
    }
    assert!(!env.ws.join("pkg").exists());
    // write 的备份也可以 purge
    let o = run(
        c,
        &["write", "b", "proj:out/c.txt", "--content", "C", "--json"],
    );
    let op = json_of(&o)["op_id"].as_str().unwrap().to_string();
    let o = run(c, &["purge", "b", &op]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("backup copies"), "{}", text(&o));
    assert_eq!(fs::read_to_string(env.ws.join("out/c.txt")).unwrap(), "C");

    // exec --script：多行脚本免转义，CRLF 也能在 sh 下运行
    let script = env.server_home.parent().unwrap().join("s.txt");
    let body = if cfg!(windows) {
        "$a = 'x\"y'\r\n$b = 2\r\nWrite-Output \"$a-$($b + 1)\"\r\n"
    } else {
        "a='x\"y'\r\nb=2\r\necho \"$a-$((b + 1))\"\r\n"
    };
    fs::write(&script, format!("\u{feff}{body}")).unwrap();
    let o = run(c, &["exec", "b", "--script", script.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("x\"y-3"),
        "{}",
        text(&o)
    );
    // 脚本与命令不能同时给出；cmd 不支持多行
    let o = run(
        c,
        &["exec", "b", "--script", script.to_str().unwrap(), "echo"],
    );
    assert!(!o.status.success(), "{}", text(&o));
    if cfg!(windows) {
        let o = run(
            c,
            &[
                "exec",
                "b",
                "--shell",
                "cmd",
                "--script",
                script.to_str().unwrap(),
            ],
        );
        assert_eq!(o.status.code(), Some(110), "{}", text(&o));
    }
}

/// 禁止借道：受限调用方在服务端 exec 里不能再用 agent-cli-x 访问其他节点或管理凭据。
#[test]
fn no_relay_blocks_hop() {
    let env = setup();
    let c = &env.client_home;
    let s = &env.server_home;

    // 服务端自己登记一个对端（模拟 C 持有 A 的凭据）；serve 的 exec 子进程继承同一个数据目录
    let tok = cfg_token(&s.join("config.toml"));
    let o = run(
        s,
        &[
            "peer",
            "add",
            "self",
            &env.listen,
            "--token",
            &tok,
            "--fingerprint",
            &env.fp,
        ],
    );
    assert!(o.status.success(), "{}", text(&o));

    // 受限调用方 g
    let o = run(s, &["token", "add", "guest", "--no-relay", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let gt = json_of(&o)["token"].as_str().unwrap().to_string();
    let o = run(
        c,
        &[
            "peer",
            "add",
            "g",
            &env.listen,
            "--token",
            &gt,
            "--fingerprint",
            &env.fp,
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let list = json_of(&run(s, &["token", "list", "--json"]));
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == "guest" && t["no_relay"] == true),
        "{list}"
    );

    let call = |args: &str| {
        if cfg!(windows) {
            format!("& '{BIN}' {args}")
        } else {
            format!("'{BIN}' {args}")
        }
    };
    let hop = call("info self");

    // 不受限的调用方可以借道
    let o = run(c, &["exec", "b", &hop]);
    assert!(o.status.success(), "{}", text(&o));

    // 受限：借道、凭据管理被拒（102），--env 也清不掉标记
    let o = run(c, &["exec", "g", &hop]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    assert!(text(&o).contains("not allowed to relay"), "{}", text(&o));
    let o = run(c, &["exec", "g", "--env", "AGENT_CLI_X_NO_RELAY=", &hop]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    for args in ["token add evil", "whoami --pair", "peer list"] {
        let o = run(c, &["exec", "g", &call(args)]);
        assert_eq!(o.status.code(), Some(102), "{args}: {}", text(&o));
    }
    // 不联网、不涉及凭据的本地命令放行
    for args in ["whoami", "fingerprint", "doctor --json"] {
        let o = run(c, &["exec", "g", &call(args)]);
        assert_ne!(o.status.code(), Some(102), "{args}: {}", text(&o));
    }

    // 后台任务同样受限
    let o = run(c, &["exec", "g", "--detach", "--json", &hop]);
    assert!(o.status.success(), "{}", text(&o));
    let id = json_of(&o)["job_id"].as_str().unwrap().to_string();
    let o = run(c, &["job", "logs", "g", &id, "--follow"]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));

    // info 告知调用方自己的限制
    let v = json_of(&run(c, &["info", "g", "--json"]));
    assert_eq!(v["caller"], "guest", "{v}");
    assert_eq!(v["caller_no_relay"], true, "{v}");
    assert!(text(&run(c, &["info", "g"])).contains("Relay barred"));

    // 取消限制后几秒内生效
    let o = run(s, &["token", "set", "guest", "--allow-relay"]);
    assert!(o.status.success(), "{}", text(&o));
    let o = wait_code(c, &["exec", "g", &hop], 0);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert_eq!(
        run(s, &["token", "set", "default", "--no-relay"])
            .status
            .code(),
        Some(110)
    );
}

/// peer list：补不全系统信息的离线对端记下尝试时间，之后不再每次联网重试。
#[test]
fn peer_list_offline_not_retried() {
    let env = setup();
    let c = &env.client_home;
    let peers_toml = c.join("peers.toml");
    let mut body = fs::read_to_string(&peers_toml).unwrap();
    body.push_str(
        "\n[peers.dead]\naddr = \"127.0.0.1:1\"\ntoken = \"x\"\nfingerprint = \"sha256:00\"\n",
    );
    fs::write(&peers_toml, body).unwrap();

    let o = run(c, &["peer", "list", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let body = fs::read_to_string(&peers_toml).unwrap();
    let dead = body.split("[peers.dead]").nth(1).unwrap();
    assert!(dead.contains("info_tried"), "{body}");

    // 第二次不再联网：文件不变
    let o = run(c, &["peer", "list"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(fs::read_to_string(&peers_toml).unwrap(), body);
}

#[test]
fn incremental_job_logs() {
    let env = setup();
    let c = &env.client_home;
    let cmd = if cfg!(windows) {
        "'first'; while (!(Test-Path release.log)) {Start-Sleep -Milliseconds 100}; 'done'; 'done'; exit 7"
    } else {
        "echo first; while [ ! -f release.log ]; do sleep 0.1; done; echo done; echo done; exit 7"
    };
    let job = json_of(&run(
        c,
        &["exec", "b", "--detach", "--timeout", "30", "--json", cmd],
    ));
    let id = job["job_id"].as_str().unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let first = loop {
        let o = run(c, &["job", "logs", "b", id, "--json"]);
        assert!(o.status.success(), "{}", text(&o));
        let v = json_of(&o);
        assert_eq!(v["status"], "running");
        assert!(v["exit_code"].is_null());
        if v["stdout"].as_str().unwrap().contains("first") {
            break v;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    };
    let offset = first["offset"].to_string();
    assert_eq!(offset, first["stdout"].as_str().unwrap().len().to_string());
    let poll = json_of(&run(
        c,
        &["job", "logs", "b", id, "--json", "--offset", &offset],
    ));
    assert_eq!(poll["stdout"], "");
    assert_eq!(poll["offset"], first["offset"]);
    fs::write(env.ws.join("release.log"), "go").unwrap();
    let o = run(
        c,
        &[
            "job", "logs", "b", id, "--json", "--offset", &offset, "--follow", "--smart",
        ],
    );
    assert_eq!(o.status.code(), Some(7), "{}", text(&o));
    let end = json_of(&o);
    assert_eq!(end["status"], "exited");
    assert_eq!(end["exit_code"], 7);
    assert!(end["ms"].is_u64());
    assert!(end["stdout"].as_str().unwrap().contains("×2"));
    let raw = fs::read_to_string(end["log"].as_str().unwrap()).unwrap();
    assert_eq!(raw.lines().collect::<Vec<_>>(), ["done", "done"]);
    assert_eq!(
        end["offset"],
        first["offset"].as_u64().unwrap() + raw.len() as u64
    );
    let repeat = json_of(&run(
        c,
        &[
            "job",
            "logs",
            "b",
            id,
            "--json",
            "--offset",
            &end["offset"].to_string(),
        ],
    ));
    assert_eq!(repeat["stdout"], "");
    let dir = env.server_home.join("jobs").join(id);
    // Split a UTF-8 character across server frames in a completed job fixture.
    let body = format!("{}汉字\nend\n", "x".repeat(32767));
    fs::write(dir.join("output.log"), &body).unwrap();
    let full = json_of(&run(c, &["job", "logs", "b", id, "--json", "--full"]));
    assert_eq!(full["stdout"], body);
    assert_eq!(full["offset"], body.len());
    for invalid in ["32768", "1000000"] {
        let o = run(c, &["job", "logs", "b", id, "--offset", invalid]);
        assert_eq!(o.status.code(), Some(110), "{}", text(&o));
    }
    let meta = dir.join("meta.json");
    let mut m: serde_json::Value = serde_json::from_slice(&fs::read(&meta).unwrap()).unwrap();
    m["log_error"] = serde_json::json!("remote disk full");
    fs::write(meta, m.to_string()).unwrap();
    let v = json_of(&run(c, &["job", "logs", "b", id, "--json"]));
    assert_eq!(v["remote_log_error"], "remote disk full");
    // Only acknowledge whole frames on an interrupted read.
    let mut broken = vec![b'a'; 32768];
    broken.push(0xff);
    fs::write(dir.join("output.log"), broken).unwrap();
    let o = run(c, &["job", "logs", "b", id, "--json", "--smart"]);
    assert_eq!(o.status.code(), Some(107), "{}", text(&o));
    let partial = json_of(&o);
    assert_eq!(partial["status"], "unknown");
    assert!(partial["exit_code"].is_null());
    assert_eq!(partial["offset"], 32768);
    assert_eq!(
        fs::metadata(partial["log"].as_str().unwrap())
            .unwrap()
            .len(),
        32768
    );
    assert!(String::from_utf8_lossy(&o.stderr).contains("--offset 32768"));

    let wait = if cfg!(windows) {
        "Start-Sleep -Seconds 30"
    } else {
        "sleep 30"
    };
    let job = json_of(&run(
        c,
        &["exec", "b", "--detach", "--timeout", "1", "--json", wait],
    ));
    let o = run(
        c,
        &[
            "job",
            "logs",
            "b",
            job["job_id"].as_str().unwrap(),
            "--follow",
            "--json",
        ],
    );
    assert_eq!(o.status.code(), Some(104), "{}", text(&o));
    let result = json_of(&o);
    assert_eq!(result["status"], "timed_out");
    assert_eq!(result["timed_out"], true);
    assert_eq!(result["exit_code"], 124);
}

#[test]
fn output_limits_save_context() {
    let env = setup();
    let c = &env.client_home;

    // Desktop reads use the same bounded interface in text/JSON; disabled permission
    // must reject before touching an interactive desktop, including on Windows CI.
    for json in [false, true] {
        let mut args = vec!["desktop", "windows", "b", "--max", "1"];
        if json {
            args.push("--json");
        }
        let o = run(c, &args);
        assert_eq!(
            o.status.code(),
            Some(if cfg!(windows) { 102 } else { 113 }),
            "{}",
            text(&o)
        );
        assert!(o.stdout.is_empty());
    }
    let o = run(c, &["desktop", "windows", "b", "--max", "0"]);
    assert_eq!(o.status.code(), Some(110), "{}", text(&o));
    let o = run(c, &["desktop", "screenshot", "b", "--region", "0,0,0,10"]);
    assert_eq!(o.status.code(), Some(110), "{}", text(&o));

    // exec：长输出头尾截断，--json 同样截断，完整日志留在本地
    let many = if cfg!(windows) {
        "1..1000 | % { \"line$_\" }"
    } else {
        "seq 1 1000 | sed 's/^/line/'"
    };
    let o = run(c, &["exec", "b", many]);
    assert!(o.status.success(), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert_eq!(out.lines().count(), 200, "{out}");
    assert!(
        out.starts_with("line1\n") || out.starts_with("line1\r\n"),
        "{out}"
    );
    assert!(out.trim_end().ends_with("line1000"), "{out}");
    assert!(text(&o).contains("800 lines omitted"), "{}", text(&o));

    let o = run(c, &["exec", "b", "--json", many]);
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(v["truncated"], true, "{v}");
    assert_eq!(v["omitted_lines"], 800, "{v}");
    let stdout = v["stdout"].as_str().unwrap();
    assert!(stdout.contains("800 lines omitted"), "{stdout}");
    assert!(stdout.lines().count() < 210, "{stdout}");
    let log = v["log"].as_str().unwrap();
    assert!(
        !stdout.contains(log),
        "JSON must only report the full log path once"
    );
    let full = fs::read_to_string(log).unwrap();
    assert_eq!(full.lines().count(), 1000);

    let o = run(c, &["exec", "b", "--json", "--full", many]);
    assert_eq!(
        json_of(&o)["stdout"].as_str().unwrap().lines().count(),
        1000
    );

    // Explicit JSON --full uses one bounded prefix and keeps the rest on disk.
    let big_stdout = if cfg!(windows) {
        "'x' * 1050000"
    } else {
        "printf '%01050000d' 0"
    };
    let o = run(c, &["exec", "b", "--full", "--json", big_stdout]);
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    let log = fs::read(v["log"].as_str().unwrap()).unwrap();
    assert!(log.len() >= 1_050_000);
    assert_eq!(v["omitted_bytes"], log.len() - 1024 * 1024);
    assert!(v["stdout"]
        .as_str()
        .unwrap()
        .as_bytes()
        .starts_with(&log[..1024 * 1024]));

    // Success can hide a diagnostic. Folding is opt-in and must not affect the saved log.
    let repeat = if cfg!(windows) {
        "1..499 | % { 'progress' }; 'ERROR unique'; 1..500 | % { 'progress' }"
    } else {
        "awk 'BEGIN {for(i=1;i<=1000;i++) print(i==500?\"ERROR unique\":\"progress\")}'"
    };
    let raw = run(c, &["exec", "b", repeat]);
    assert_eq!(
        String::from_utf8_lossy(&raw.stdout)
            .matches("progress")
            .count(),
        200
    );
    let smart = run(c, &["exec", "b", "--smart", repeat]);
    assert!(smart.status.success(), "{}", text(&smart));
    let folded = String::from_utf8(smart.stdout).unwrap();
    assert_eq!(folded.lines().count(), 3);
    assert!(folded.contains("×499") && folded.contains("ERROR unique") && folded.contains("×500"));
    for target in ["b", "@all"] {
        let o = run(c, &["exec", target, "--smart", "--json", repeat]);
        assert!(o.status.success(), "{}", text(&o));
        let v = json_of(&o);
        let r = if target == "b" { &v } else { &v["results"][0] };
        assert_eq!(r["exit_code"], 0);
        assert_eq!(r["stdout"], folded);
        assert_eq!(r["omitted_lines"], 997);
        let log = fs::read_to_string(r["log"].as_str().unwrap()).unwrap();
        assert_eq!(log.lines().count(), 1000);
        assert_eq!(log.lines().nth(499), Some("ERROR unique"));
        assert_eq!(
            r["omitted_bytes"],
            997 * log.split_inclusive('\n').next().unwrap().len()
        );
    }
    // A directory creation failure must never fabricate a recovery path.
    let blocked = c.join("blocked");
    fs::create_dir(&blocked).unwrap();
    fs::copy(c.join("peers.toml"), blocked.join("peers.toml")).unwrap();
    fs::write(blocked.join("logs"), "not a directory").unwrap();
    for target in ["b", "@all"] {
        let o = run(&blocked, &["exec", target, "--smart", "--json", repeat]);
        let v = json_of(&o);
        let r = if target == "b" { &v } else { &v["results"][0] };
        assert_eq!(r["truncated"], true);
        assert!(r["log"].is_null() && r["log_error"].as_str().unwrap().contains("unavailable"));
    }
    let o = run(&blocked, &["exec", "b", many]);
    assert!(text(&o).contains("full log unavailable") && !text(&o).contains("full output:"));
    for other in ["--out", "--full", "--detach"] {
        let mut args = vec!["exec", "b", "--smart", other];
        if other == "--out" {
            args.push("unused");
        }
        args.push("echo nope");
        assert!(!run(c, &args).status.success());
    }

    // A cut within one line is truncation too; its complete log must survive.
    let long_line = if cfg!(windows) {
        "'x' * 5000"
    } else {
        "printf '%05000d\\n' 0"
    };
    let o = run(c, &["exec", "b", "--json", long_line]);
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(v["truncated"], true);
    assert!(v["omitted_bytes"].as_u64().unwrap() >= 3000);
    let log = fs::read_to_string(v["log"].as_str().unwrap()).unwrap();
    assert!(log.len() >= 5000);
    assert!(v["stdout"].as_str().unwrap().contains("line truncated"));

    let long_error = if cfg!(windows) {
        "('x' * 5000) + 'ERROR at end'"
    } else {
        "printf '%05000dERROR at end\\n' 0"
    };
    let smart = json_of(&run(c, &["exec", "b", "--smart", "--json", long_error]));
    assert!(smart["stdout"].as_str().unwrap().contains("ERROR at end"));
    assert!(fs::metadata(smart["log"].as_str().unwrap()).unwrap().len() > 5000);

    // read：不给结束行时只读一个窗口，并提示下一段的范围
    let big: String = (1..=2500).map(|i| format!("row{i}\n")).collect();
    fs::write(env.ws.join("big.txt"), big).unwrap();
    let o = run(c, &["read", "b", "proj:big.txt"]);
    assert!(o.status.success(), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert_eq!(out.lines().count(), 2000);
    assert!(text(&o).contains("--lines 2001:"), "{}", text(&o));
    let o = run(c, &["read", "b", "proj:big.txt", "--lines", "2001:"]);
    let out = String::from_utf8_lossy(&o.stdout).to_string();
    assert_eq!(out.lines().count(), 500);
    assert!(out.starts_with("row2001\n"), "{out}");
    let o = run(c, &["read", "b", "proj:big.txt", "--lines", "1:2500"]);
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 2500);

    // read：单次窗口还受 64KB 限制
    let wide: String = (1..=1000).map(|i| format!("{i:0>200}\n")).collect();
    fs::write(env.ws.join("wide.txt"), wide).unwrap();
    let o = run(c, &["read", "b", "proj:wide.txt", "--json"]);
    let v = json_of(&o);
    assert_eq!(v["truncated"], true, "{v}");
    assert!(v["content"].as_str().unwrap().len() <= 64 * 1024);

    // A 600KB first line is bounded, hashed correctly and cannot block subsequent lines.
    let enormous = "x".repeat(600 * 1024) + "\nsecond\n";
    fs::write(env.ws.join("enormous.txt"), &enormous).unwrap();
    let o = run(c, &["read", "b", "proj:enormous.txt", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(v["end"], 2);
    assert_eq!(v["clipped_lines"], 1);
    assert!(v["omitted_bytes"].as_u64().unwrap() > 600_000);
    assert!(v["content"].as_str().unwrap().ends_with("\nsecond\n"));
    assert!(v["content"].as_str().unwrap().len() < 2100);
    assert!(v["full_text"].as_str().unwrap().contains(" get "));
    let o = run(c, &["read", "b", "proj:enormous.txt", "--lines", "1:1"]);
    assert_eq!(o.status.code(), Some(110), "{}", text(&o));
    assert!(text(&o).contains("agent-cli-x get"));
    let o = run(c, &["read", "b", "proj:enormous.txt", "--lines", "2:2"]);
    assert_eq!(String::from_utf8_lossy(&o.stdout), "second\n");

    let unicode = "汉".repeat(3000) + "\n";
    fs::write(env.ws.join("unicode.txt"), unicode).unwrap();
    let v = json_of(&run(c, &["read", "b", "proj:unicode.txt", "--json"]));
    let content = v["content"].as_str().unwrap();
    assert!(content.contains("line truncated"));
    assert!(!content.contains('\u{fffd}'));
    assert_eq!(v["omitted_bytes"], 3000);
    let o = run(c, &["read", "b", "proj:unicode.txt", "--lines", "1:1"]);
    assert_eq!(String::from_utf8_lossy(&o.stdout).chars().count(), 3001);

    // Lossy UTF-8 decoding must not turn an explicit range into a zero-progress page.
    fs::write(env.ws.join("lossy.txt"), vec![0xff; 200 * 1024]).unwrap();
    let o = run(c, &["read", "b", "proj:lossy.txt", "--lines", "1:1"]);
    assert_eq!(o.status.code(), Some(110), "{}", text(&o));
    assert!(text(&o).contains("agent-cli-x get"));

    // ls：--max 限制条目数
    fs::create_dir_all(env.ws.join("many")).unwrap();
    for i in 0..30 {
        fs::write(env.ws.join(format!("many/f{i}.txt")), "x").unwrap();
    }
    let o = run(c, &["ls", "b", "proj:many", "--max", "10"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 10);
    assert!(text(&o).contains("--max 10"), "{}", text(&o));
    // The byte limit also applies to JSON; stable offsets retrieve every entry once.
    fs::create_dir_all(env.ws.join("long-names")).unwrap();
    for i in 0..500 {
        fs::write(
            env.ws
                .join("long-names")
                .join(format!("{i:04}{}", "x".repeat(160))),
            "",
        )
        .unwrap();
    }
    let mut offset = 0;
    let mut paths = std::collections::BTreeSet::new();
    loop {
        let o = run(
            c,
            &[
                "ls",
                "b",
                "proj:long-names",
                "--offset",
                &offset.to_string(),
                "--json",
            ],
        );
        assert!(o.status.success(), "{}", text(&o));
        assert!(o.stdout.len() <= 64 * 1024);
        let v = json_of(&o);
        for e in v["entries"].as_array().unwrap() {
            assert!(paths.insert(e["path"].as_str().unwrap().to_string()));
        }
        match v["next_offset"].as_u64() {
            Some(next) => {
                assert!(next > offset);
                offset = next;
            }
            None => break,
        }
    }
    assert_eq!(paths.len(), 500);
    let o = run(c, &["ls", "b", "proj:long-names", "--full", "--json"]);
    assert!(o.stdout.len() > 64 * 1024);
    assert_eq!(json_of(&o)["entries"].as_array().unwrap().len(), 500);

    // Match rows use the same byte/page limits and report character cuts.
    fs::write(
        env.ws.join("matches.txt"),
        ("MATCH ".to_string() + &"x".repeat(400) + "\n").repeat(230),
    )
    .unwrap();
    let o = run(c, &["grep", "b", "MATCH", "proj:matches.txt", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(o.stdout.len() <= 64 * 1024);
    let v = json_of(&o);
    assert!(v["next_offset"].as_u64().unwrap() > 0);
    assert!(v["omitted_chars"].as_u64().unwrap() > 0);
    let next = v["next_offset"].as_u64().unwrap().to_string();
    let o = run(
        c,
        &[
            "grep",
            "b",
            "MATCH",
            "proj:matches.txt",
            "--offset",
            &next,
            "--json",
        ],
    );
    assert_eq!(
        json_of(&o)["matches"][0]["line"].as_u64().unwrap(),
        next.parse::<u64>().unwrap() + 1
    );
    let v = json_of(&run(
        c,
        &["grep", "b", "MATCH", "proj:matches.txt", "--full", "--json"],
    ));
    assert_eq!(v["matches"][0]["text"].as_str().unwrap().len(), 406);
}

/// 测试结束（含断言失败）时结束 restart 拉起的脱离进程。
struct PidGuard(std::cell::Cell<u64>);

impl Drop for PidGuard {
    fn drop(&mut self) {
        kill_pid(self.0.get());
    }
}

fn server_pid(c: &Path) -> u64 {
    let o = run(c, &["info", "b", "--json"]);
    json_of(&o)["pid"].as_u64().unwrap()
}

/// 等到地址不再接受连接（最多 10 秒）。
fn wait_closed(addr: &str) -> bool {
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(addr).is_ok() {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    true
}

#[test]
fn background_serve_reports_startup_and_survives_launcher_exit() {
    let mut env = setup();
    let s = &env.server_home;
    let c = &env.client_home;

    // 不能把 spawn 成功误报成服务就绪：端口冲突保持 I/O 退出码，原服务继续工作。
    let original_pid = server_pid(c);
    assert_eq!(original_pid, u64::from(env._server.child.id()));
    assert!(env._server.child.try_wait().unwrap().is_none());
    let o = run(s, &["serve", "--background", "--json"]);
    assert_eq!(o.status.code(), Some(107), "{}", text(&o));
    assert!(o.stdout.is_empty());
    assert!(text(&o).contains("port in use"), "{}", text(&o));
    assert_eq!(server_pid(c), original_pid);

    env._server.child.kill().unwrap();
    env._server.child.wait().unwrap();
    assert!(wait_closed(&env.listen));

    // 配置错误同样透传，且后台子进程的错误有落盘记录。
    let cfg_path = s.join("config.toml");
    let saved = s.join("config.saved");
    fs::rename(&cfg_path, &saved).unwrap();
    let o = run(s, &["serve"]);
    assert_eq!(o.status.code(), Some(109), "{}", text(&o));
    assert!(o.stdout.is_empty());
    assert!(text(&o).contains("serve-logs"));
    fs::rename(&saved, &cfg_path).unwrap();

    // output() 要等启动器退出且关闭其管道；真正的服务应仍能鉴权和执行命令。
    let o = run(s, &["serve", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(o.stderr.is_empty(), "{}", text(&o));
    let pid = json_of(&o)["pid"].as_u64().unwrap();
    let _guard = PidGuard(std::cell::Cell::new(pid));
    assert_ne!(pid, original_pid);
    assert_eq!(server_pid(c), pid);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // 无控制台的探针尝试附加到服务；ERROR_INVALID_HANDLE 表示服务没有控制台。
        let probe = Command::new("powershell")
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
            .arg(
                r#"Add-Type -TypeDefinition '
using System.Runtime.InteropServices;
public static class BackgroundConsoleProbe {
    [DllImport("kernel32.dll", SetLastError = true)]
    static extern bool AttachConsole(uint pid);
    [DllImport("kernel32.dll")]
    static extern bool FreeConsole();
    public static int Check(uint pid) {
        FreeConsole();
        if (AttachConsole(pid)) { FreeConsole(); return 1; }
        return Marshal.GetLastWin32Error() == 6 ? 0 : 2;
    }
}'; exit ([BackgroundConsoleProbe]::Check([uint32]$env:AGENT_CLI_X_TEST_SERVER_PID))"#,
            )
            .env("AGENT_CLI_X_TEST_SERVER_PID", pid.to_string())
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .output()
            .unwrap();
        assert!(probe.status.success(), "console probe: {}", text(&probe));
    }
    let o = run(c, &["exec", "b", "echo background-ready"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("background-ready"));
    let logs: String = fs::read_dir(s.join("serve-logs"))
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(logs.contains(&format!("serving (pid {pid})")));
    assert!(logs.contains("serve exited:"));
}

#[test]
fn stop_local_serve() {
    let mut env = setup();
    let s = &env.server_home;
    let c = &env.client_home;
    let slow = if cfg!(windows) {
        "echo before-stop; Start-Sleep -Seconds 60"
    } else {
        "echo before-stop; sleep 60"
    };
    let o = run(c, &["exec", "b", "--detach", "--json", slow]);
    let id = json_of(&o)["job_id"].as_str().unwrap().to_string();

    // 本机 stop：服务以退出码 0 结束、端口关闭，后台任务继续运行
    let o = run(s, &["stop", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(
        v["pid"].as_u64(),
        Some(u64::from(env._server.child.id())),
        "{v}"
    );
    assert_eq!(v["kept_jobs"], 1, "{v}");
    assert_eq!(v["running"], false, "{v}");
    assert!(env._server.child.wait().unwrap().success());
    assert!(TcpStream::connect(&env.listen).is_err());

    // 已停止时再次 stop 不算错误
    let o = run(s, &["stop"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("serve not running"), "{}", text(&o));

    // 重新启动后仍能看到并终止 stop 前的任务
    let o = run(s, &["serve", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let _guard = PidGuard(std::cell::Cell::new(json_of(&o)["pid"].as_u64().unwrap()));
    let o = run(c, &["job", "logs", "b", &id]);
    assert!(text(&o).contains("before-stop"), "{}", text(&o));
    assert!(run(c, &["job", "kill", "b", &id]).status.success());
}

/// 授权码全部到期且没有其他长期访问方时，serve 自动以退出码 0 停止。
#[test]
fn code_expiry_stops_serve() {
    let mut env = setup();
    let s = &env.server_home;
    let o = run(s, &["token", "add", "guest", "--code", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    // 等巡检至少看到一次有效授权码
    std::thread::sleep(Duration::from_secs(7));
    assert!(env._server.child.try_wait().unwrap().is_none());
    let tp = s.join("tokens.toml");
    let t = fs::read_to_string(&tp).unwrap();
    let t: Vec<_> = t
        .lines()
        .map(|l| {
            if l.starts_with("expires") {
                "expires = 1"
            } else {
                l
            }
        })
        .collect();
    fs::write(
        &tp,
        t.join(
            "
",
        ),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(st) = env._server.child.try_wait().unwrap() {
            break st;
        }
        assert!(
            Instant::now() < deadline,
            "serve 未自动停止: {}",
            serve_log(s)
        );
        std::thread::sleep(Duration::from_millis(200));
    };
    assert!(status.success());
    assert!(serve_log(s).contains("guest expired"), "{}", serve_log(s));
    assert!(wait_closed(&env.listen));
}

#[test]
fn workspace_add_remove_restarts_serve() {
    let env = setup();
    let s = &env.server_home;
    let c = &env.client_home;
    let guard = PidGuard(std::cell::Cell::new(0));
    let extra = env.ws.parent().unwrap().join("extra");
    fs::create_dir_all(&extra).unwrap();
    let extra_s = extra.to_string_lossy().to_string();

    // 名称不合法：直接拒绝，不改配置
    let cfg_path = s.join("config.toml");
    let before = fs::read_to_string(&cfg_path).unwrap();
    let o = run(s, &["workspace", "add", "x", &extra_s]);
    assert_eq!(o.status.code(), Some(109), "{}", text(&o));
    assert_eq!(fs::read_to_string(&cfg_path).unwrap(), before);

    // 已授权的调用方远程登记：对端改写配置（保留注释）并重启，随即可用
    let o = run(
        c,
        &[
            "workspace",
            "add",
            "b",
            "extra",
            &extra_s,
            "--default",
            "--allow",
            "rcud",
            "--json",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(v["serve"], "restarted", "{v}");
    assert_eq!(v["default"], true, "{v}");
    guard.0.set(server_pid(c));
    assert!(fs::read_to_string(&cfg_path)
        .unwrap()
        .contains("# agent-cli-x server config"));
    let o = run(c, &["write", "b", "note.txt", "--content", "hi"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(fs::read_to_string(extra.join("note.txt")).unwrap(), "hi");
    let o = run(c, &["workspace", "remove", "b", "nope"]);
    assert_eq!(o.status.code(), Some(103), "{}", text(&o));

    // 本机删除一个、远程删除另一个
    let o = run(s, &["workspace", "remove", "extra"]);
    assert!(text(&o).contains("serve restarted"), "{}", text(&o));
    guard.0.set(server_pid(c));
    let o = run(c, &["workspace", "remove", "b", "proj"]);
    assert!(
        text(&o).contains("b: removed workspace proj"),
        "{}",
        text(&o)
    );
    guard.0.set(server_pid(c));

    // 一个工作区都没有：自动使用用户主目录作为工作区 home，exec 直接可用
    let v = json_of(&run(c, &["info", "b", "--json"]));
    assert_eq!(v["auto_workspace"], true, "{v}");
    assert_eq!(v["workspaces"][0]["name"], "home", "{v}");
    assert!(text(&run(c, &["info", "b"])).contains("automatic"));
    let o = run(c, &["exec", "b", "echo auto-home"]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("auto-home"), "{}", text(&o));
}

#[test]
fn restart_set_port_config_fallback() {
    let env = setup();
    let c = &env.client_home;
    let s = &env.server_home;
    let cfg_path = s.join("config.toml");
    let pid0 = server_pid(c);

    // restart：不替换二进制，以新进程重新上线
    let o = run(c, &["restart", "b", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let pid1 = server_pid(c);
    let guard = PidGuard(std::cell::Cell::new(pid1));
    assert_ne!(pid0, pid1);

    // 配置改坏：serve --check 报错，restart 被拒（109），服务不受影响
    let good = fs::read_to_string(&cfg_path).unwrap();
    fs::write(&cfg_path, format!("{good}\nbogus_key = 1\n")).unwrap();
    assert_eq!(run(s, &["serve", "--check"]).status.code(), Some(109));
    let o = run(c, &["restart", "b"]);
    assert_eq!(o.status.code(), Some(109), "{}", text(&o));
    assert!(text(&o).contains("cancelled"), "{}", text(&o));
    assert_eq!(server_pid(c), pid1);
    fs::write(&cfg_path, &good).unwrap();
    assert!(run(s, &["serve", "--check"]).status.success());

    // set-port：不重启，经新端口确认后切换，写入配置并更新本机登记的地址
    let port = free_port();
    let new_listen = format!("127.0.0.1:{port}");
    let o = run(c, &["set-port", "b", &port.to_string()]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(text(&o).contains("peer set"), "{}", text(&o));
    let peers = fs::read_to_string(c.join("peers.toml")).unwrap();
    assert!(peers.contains(&new_listen), "{peers}");
    let cfg = fs::read_to_string(&cfg_path).unwrap();
    assert!(cfg.contains(&format!("listen = \"{new_listen}\"")), "{cfg}");
    assert_eq!(server_pid(c), pid1);
    assert!(wait_closed(&env.listen), "旧端口仍在监听");

    // peer set：连不上新地址时不保存；连得上才保存
    let o = run(c, &["peer", "set", "b", "--addr", &env.listen]);
    assert_eq!(o.status.code(), Some(100), "{}", text(&o));
    let peers = fs::read_to_string(c.join("peers.toml")).unwrap();
    assert!(peers.contains(&new_listen), "{peers}");
    let o = run(c, &["peer", "set", "b", "--addr", &new_listen]);
    assert!(o.status.success(), "{}", text(&o));

    // 配置改坏后启动：回退到上次可用的配置运行，info 报告异常，restart / set-port 被拒
    let good = fs::read_to_string(&cfg_path).unwrap();
    fs::write(&cfg_path, format!("{good}\nbogus_key = 1\n")).unwrap();
    kill_pid(pid1);
    assert!(wait_closed(&new_listen), "serve 未退出");
    let mut child = Command::new(BIN)
        .args(["serve", "--foreground"])
        .env("AGENT_CLI_X_HOME", s)
        .env("AGENT_CLI_X_NO_UPDATE_CHECK", "1")
        .env("AGENT_CLI_X_FIREWALL", "off")
        .env("AGENT_CLI_X_RESTART", "spawn")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    guard.0.set(u64::from(child.id()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(&new_listen).is_err() {
        assert!(Instant::now() < deadline, "回退配置后 serve 未启动");
        std::thread::sleep(Duration::from_millis(100));
    }
    let v = json_of(&run(c, &["info", "b", "--json"]));
    assert!(
        v["config_error"]
            .as_str()
            .unwrap_or_default()
            .contains("bogus_key"),
        "{v}"
    );
    assert!(text(&run(c, &["info", "b"])).contains("Config error"));
    assert!(text(&run(c, &["info", "@all"])).contains("config error"));
    assert_eq!(run(c, &["restart", "b"]).status.code(), Some(109));
    let o = run(c, &["set-port", "b", &free_port().to_string()]);
    assert_eq!(o.status.code(), Some(105), "{}", text(&o));
    let o = run(s, &["doctor", "--no-peers"]);
    assert!(text(&o).contains("last-good"), "{}", text(&o));

    // 端口上不是 serve（接受连接后立即关闭）：握手失败要说明可能原因
    let fake = TcpListener::bind("127.0.0.1:0").unwrap();
    let fake_addr = fake.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for st in fake.incoming() {
            drop(st);
        }
    });
    let peers = fs::read_to_string(c.join("peers.toml"))
        .unwrap()
        .replace(&new_listen, &fake_addr);
    fs::write(c.join("peers.toml"), peers).unwrap();
    let o = run(c, &["info", "b"]);
    assert_eq!(o.status.code(), Some(100), "{}", text(&o));
    assert!(text(&o).contains("TCP connected"), "{}", text(&o));
    let _ = child.kill();
    let _ = child.wait();
}

/// 调用方读得慢时，命令早已退出，积压的输出也不能因排空时限被丢掉。
#[test]
fn slow_reader_keeps_the_whole_output() {
    let env = setup();
    let large = ("x".repeat(1000) + "\n").repeat(20_000) + "FINAL_ERROR_MARKER\n";
    fs::write(env.ws.join("large.log"), &large).unwrap();
    let cmd = if cfg!(windows) {
        "Get-Content -LiteralPath large.log"
    } else {
        "cat large.log"
    };
    let child = Command::new(BIN)
        .args(["exec", "b", "--full", cmd])
        .env("AGENT_CLI_X_HOME", &env.client_home)
        .env("AGENT_CLI_X_NO_UPDATE_CHECK", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // 超过服务端排空时限（2 秒）后才开始读
    std::thread::sleep(Duration::from_secs(5));
    let o = child.wait_with_output().unwrap();
    assert!(o.status.success(), "{:?}", o.status);
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(
        out.trim_end().ends_with("FINAL_ERROR_MARKER"),
        "got {} of {} bytes",
        out.len(),
        large.len()
    );
}

#[test]
fn multi_output_preserves_the_real_tail() {
    let env = setup();
    let c = &env.client_home;
    let token = cfg_token(&env.server_home.join("config.toml"));
    let o = run(
        c,
        &[
            "peer",
            "add",
            "c",
            &env.listen,
            "--token",
            &token,
            "--fingerprint",
            &env.fp,
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let large = ("x".repeat(1000) + "\n").repeat(10_000) + "FINAL_ERROR_MARKER\n";
    fs::write(env.ws.join("large.log"), &large).unwrap();
    let cmd = if cfg!(windows) {
        "Get-Content -LiteralPath large.log"
    } else {
        "cat large.log"
    };
    for json in [false, true] {
        let mut args = vec!["exec", "b,c"];
        if json {
            args.push("--json");
        }
        args.push(cmd);
        let o = run(c, &args);
        assert!(o.status.success(), "{}", text(&o));
        assert!(o.stdout.len() < 40 * 1024);
        if json {
            for result in json_of(&o)["results"].as_array().unwrap() {
                assert!(result["stdout"]
                    .as_str()
                    .unwrap()
                    .trim_end()
                    .ends_with("FINAL_ERROR_MARKER"));
                assert_eq!(result["truncated"], true);
                let log = fs::read_to_string(result["log"].as_str().unwrap()).unwrap();
                assert!(log.trim_end().ends_with("FINAL_ERROR_MARKER"));
                assert!(log.len() > 8 * 1024 * 1024);
            }
        } else {
            assert_eq!(
                String::from_utf8_lossy(&o.stdout)
                    .matches("FINAL_ERROR_MARKER")
                    .count(),
                2
            );
        }
    }
}

#[cfg(unix)]
#[test]
fn rollback_rechecks_replaced_parent_paths() {
    let env = setup();
    let c = &env.client_home;
    fs::create_dir_all(env.ws.join("safe")).unwrap();
    fs::write(env.ws.join("safe/a.txt"), "workspace original").unwrap();
    let outside = env.ws.parent().unwrap().join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("a.txt"), "outside original").unwrap();
    let v = json_of(&run(
        c,
        &[
            "write",
            "b",
            "proj:safe/a.txt",
            "--content",
            "changed",
            "--json",
        ],
    ));
    fs::rename(env.ws.join("safe"), env.ws.join("safe-saved")).unwrap();
    std::os::unix::fs::symlink(&outside, env.ws.join("safe")).unwrap();
    let o = run(c, &["rollback", "b", v["op_id"].as_str().unwrap()]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    assert_eq!(
        fs::read_to_string(outside.join("a.txt")).unwrap(),
        "outside original"
    );
}

#[cfg(any(windows, target_os = "linux"))]
#[test]
fn trash_operations_keep_distinct_identities() {
    let env = setup();
    let c = &env.client_home;
    fs::write(env.ws.join("same.txt"), "version-one").unwrap();
    let first = json_of(&run(c, &["rm", "b", "proj:same.txt", "--json"]));
    fs::write(env.ws.join("same.txt"), "version-two").unwrap();
    let second = json_of(&run(c, &["rm", "b", "proj:same.txt", "--json"]));
    let a = first["op_id"].as_str().unwrap();
    let b = second["op_id"].as_str().unwrap();
    let o = run(c, &["purge", "b", b]);
    assert!(o.status.success(), "{}", text(&o));
    let o = run(c, &["rollback", "b", a]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        fs::read_to_string(env.ws.join("same.txt")).unwrap(),
        "version-one"
    );
    let o = run(c, &["purge", "b", a]);
    assert!(o.status.success(), "{}", text(&o));
}

/// A scripted origin records the actual method, range and validator for each request.
fn fetch_origin(replies: Vec<&'static str>) -> (String, std::sync::mpsc::Receiver<String>) {
    use std::io::{BufRead, BufReader, Write};
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/asset?token=secret", server.local_addr().unwrap());
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for reply in replies {
            let (mut conn, _) = server.accept().unwrap();
            conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut request = String::new();
            let mut r = BufReader::new(&conn);
            while !request.ends_with("\r\n\r\n") {
                if r.read_line(&mut request).unwrap() == 0 {
                    break;
                }
            }
            tx.send(request).unwrap();
            conn.write_all(reply.as_bytes()).unwrap();
        }
    });
    (url, rx)
}

#[test]
fn fetch_download_modes_and_integrity() {
    const FULL: &str = "HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabc";
    const SHA: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    let disabled = setup();
    for via in ["auto", "peer"] {
        let o = run(
            &disabled.client_home,
            &[
                "fetch",
                "b",
                "http://127.0.0.1:1/",
                "--via",
                via,
                "--out",
                disabled.ws.join("no").to_str().unwrap(),
            ],
        );
        assert_eq!(o.status.code(), Some(102), "{}", text(&o));
        assert!(text(&o).contains("net_proxy"));
    }
    drop(disabled);
    let env = setup_options(
        false,
        &[(
            "net_proxy = false",
            "net_proxy = true\nnet_proxy_local = true",
        )],
    );
    let c = &env.client_home;
    let out = env.ws.join("asset.bin");
    let dest = out.to_str().unwrap();
    let redirect = "HTTP/1.1 302 Found\r\nLocation: /file\r\n\r\n";
    let chunks =
        "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n1\r\na\r\n2\r\nbc\r\n0\r\n\r\n";
    for (via, expected, replies) in [
        ("auto", "proxy", vec![redirect, FULL]),
        ("auto", "peer", vec!["", FULL]),
        ("peer", "peer", vec![chunks]),
    ] {
        let (url, requests) = fetch_origin(replies);
        let o = run(
            c,
            &[
                "fetch", "b", &url, "--out", dest, "--via", via, "--sha256", SHA, "--json",
            ],
        );
        assert!(o.status.success(), "{}", text(&o));
        assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 1);
        let v = json_of(&o);
        assert_eq!(v["via"], expected);
        assert_eq!(v["bytes"], 3);
        assert_eq!(v["sha256"], SHA);
        assert_eq!(fs::read(&out).unwrap(), b"abc");
        assert!(requests
            .recv()
            .unwrap()
            .starts_with("GET /asset?token=secret HTTP/1.1"));
        assert!(!text(&o).contains("secret"));
        assert_eq!(
            run(c, &["fetch", "b", &url, "--out", dest]).status.code(),
            Some(105)
        );
        assert_eq!(fs::read(&out).unwrap(), b"abc");
        fs::remove_file(&out).unwrap();
    }
    let (port, bytes) = origin_server();
    let binary = format!("http://127.0.0.1:{port}/big");
    for via in ["proxy", "peer"] {
        let o = run(
            c,
            &["fetch", "b", &binary, "--out", dest, "--via", via, "--json"],
        );
        assert!(o.status.success(), "{}", text(&o));
        assert_eq!(json_of(&o)["bytes"], bytes.len());
        assert!(fs::read(&out).unwrap() == bytes);
        fs::remove_file(&out).unwrap();
        // Peer certificates are pinned only for agent-cli-x, never trusted
        // as public HTTPS origin certificates.
        let untrusted = format!("https://{}/sensitive?token=secret", env.listen);
        let o = run(
            c,
            &[
                "fetch",
                "b",
                &untrusted,
                "--out",
                dest,
                "--via",
                via,
                "--retries",
                "0",
            ],
        );
        assert!(
            !o.status.success() && !out.exists() && !text(&o).contains("secret"),
            "{}",
            text(&o)
        );
    }
    let (url, _rx) = fetch_origin(vec![FULL]);
    let o = run(
        c,
        &[
            "fetch",
            "b",
            &url,
            "--out",
            dest,
            "--via",
            "peer",
            "--sha256",
            &"0".repeat(64),
        ],
    );
    assert_eq!(o.status.code(), Some(105), "{}", text(&o));
    assert!(text(&o).contains("SHA-256 mismatch") && !text(&o).contains("secret"));
    assert!(!out.exists());
    assert!(!fs::read_dir(&env.server_home)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with(".fetch-")));
    assert!(!fs::read_dir(&env.ws)
        .unwrap()
        .flatten()
        .any(|e| e.file_name().to_string_lossy().starts_with(".acx-fetch-")));
}

#[test]
fn fetch_resume_and_retry() {
    let env = setup_options(
        false,
        &[(
            "net_proxy = false",
            "net_proxy = true\nnet_proxy_local = true",
        )],
    );
    let c = &env.client_home;
    let out = env.ws.join("artifact");
    let dest = out.to_str().unwrap();
    const PART: &str = "HTTP/1.1 200 OK\r\nContent-Length: 6\r\nETag: \"v1\"\r\n\r\nabc";
    const REST:&str="HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 3-5/6\r\nETag: \"v1\"\r\n\r\ndef";
    let (url, req) = fetch_origin(vec![PART, REST]);
    let o = run(
        c,
        &["fetch", "b", &url, "--out", dest, "--via", "peer", "--json"],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(json_of(&o)["resumed_bytes"], 3);
    assert_eq!(fs::read(&out).unwrap(), b"abcdef");
    req.recv().unwrap();
    assert!(req.recv().unwrap().contains("Range: bytes=3-"));
    fs::remove_file(&out).unwrap();
    const NEW: &str = "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nETag: \"v2\"\r\n\r\nnew";
    for (resume, second, want) in [
        ("auto", REST, "abcdef"),
        ("peer", REST, "abcdef"),
        ("proxy", NEW, "new"),
    ] {
        let (url, requests) = fetch_origin(vec![PART, second]);
        if resume != "auto" {
            let o = run(
                c,
                &[
                    "fetch",
                    "b",
                    &url,
                    "--out",
                    dest,
                    "--via",
                    "proxy",
                    "--retries",
                    "0",
                ],
            );
            assert_eq!(o.status.code(), Some(100), "{}", text(&o));
            assert!(text(&o).contains("resume") && !out.exists());
        }
        let o = run(
            c,
            &["fetch", "b", &url, "--out", dest, "--via", resume, "--json"],
        );
        assert!(o.status.success(), "{}", text(&o));
        let v = json_of(&o);
        assert_eq!(v["resumed_bytes"], if want == "new" { 0 } else { 3 });
        assert_eq!(fs::read_to_string(&out).unwrap(), want);
        assert!(!requests.recv().unwrap().contains("Range:"));
        let r = requests.recv().unwrap();
        assert!(
            r.contains("Range: bytes=3-\r\n") && r.contains("If-Range: \"v1\"\r\n"),
            "{r}"
        );
        fs::remove_file(&out).unwrap();
    }
    let (url, _rx) = fetch_origin(vec![
        PART,
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes 1-2/3\r\nContent-Length: 2\r\n\r\nxx",
        NEW,
    ]);
    let o = run(c, &["fetch", "b", &url, "--out", dest, "--via", "proxy"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout).lines().count(), 1);
    assert_eq!(fs::read(&out).unwrap(), b"new");
}

/// 迷你 HTTP 源站：GET /big 返回固定内容，POST 原样返回请求体，其余返回 `small`。
fn origin_server() -> (u16, Vec<u8>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let big: Vec<u8> = (0..8 * 1024 * 1024u32).map(|i| (i % 251) as u8).collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let body = std::sync::Arc::new(big.clone());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let body = body.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut first = String::new();
                let mut length = 0usize;
                reader.read_line(&mut first).ok()?;
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).ok()?;
                    if line.trim().is_empty() {
                        break;
                    }
                    let lower = line.to_ascii_lowercase();
                    if let Some(v) = lower.strip_prefix("content-length:") {
                        length = v.trim().parse().ok()?;
                    }
                }
                let mut upload = vec![0; length];
                reader.read_exact(&mut upload).ok()?;
                let reply: &[u8] = if first.starts_with("POST") {
                    &upload
                } else if first.starts_with("GET /big ") {
                    &body
                } else {
                    b"small"
                };
                let mut w = &stream;
                write!(
                    w,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.len()
                )
                .ok()?;
                w.write_all(reply).ok()
            });
        }
    });
    (port, big)
}

/// `proxy b -- curl -sSf --noproxy "" <extra>`：清空直连名单，让回环源站也走代理。
fn proxy_curl(client_home: &Path, extra: &[&str]) -> Output {
    let mut args = vec!["proxy", "b", "--", "curl", "-sSf", "--noproxy", ""];
    args.extend_from_slice(extra);
    run(client_home, &args)
}

#[test]
fn proxy_through_peer() {
    assert!(
        Command::new("curl").arg("--version").output().is_ok(),
        "该测试需要 curl"
    );
    let (port, big) = origin_server();
    let url = format!("http://127.0.0.1:{port}");

    // 默认关闭
    let env = setup();
    let o = run(&env.client_home, &["proxy", "b", "--", "curl", "--version"]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    assert!(text(&o).contains("net_proxy = true"), "{}", text(&o));
    drop(env);

    // 开启后默认仍拒绝访问对端的回环地址
    let env = setup_options(false, &[("net_proxy = false", "net_proxy = true")]);
    for via in ["auto", "peer"] {
        let o = run(
            &env.client_home,
            &[
                "fetch",
                "b",
                &url,
                "--via",
                via,
                "--out",
                env.ws.join("rejected").to_str().unwrap(),
            ],
        );
        assert_eq!(o.status.code(), Some(102), "{}", text(&o));
        assert!(!env.ws.join("rejected").exists());
    }
    let o = proxy_curl(&env.client_home, &[&url]);
    assert_ne!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("refused"), "{}", text(&o));
    assert!(text(&o).contains("1 failed"), "{}", text(&o));
    drop(env);

    let env = setup_options(
        false,
        &[(
            "net_proxy = false",
            "net_proxy = true\nnet_proxy_local = true",
        )],
    );
    let c = &env.client_home;
    assert!(text(&run(c, &["info", "b"])).contains("network proxy: enabled"));
    let out = env.ws.join("big.bin");
    let out_arg = out.display().to_string();
    let big_url = format!("{url}/big");
    // 普通 HTTP（绝对地址请求）与 CONNECT 隧道
    for extra in [&[][..], &["--proxytunnel"][..]] {
        let mut args = extra.to_vec();
        args.extend_from_slice(&["-o", &out_arg, &big_url]);
        let o = proxy_curl(c, &args);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o));
        assert!(
            text(&o).contains("1 connections, 8.0MB down"),
            "{}",
            text(&o)
        );
        assert!(fs::read(&out).unwrap() == big, "下载内容不一致");
        fs::remove_file(&out).unwrap();
    }
    // 上行数据
    let source = env.ws.join("upload.bin");
    fs::write(&source, &big).unwrap();
    let upload = format!("@{}", source.display());
    for extra in [&[][..], &["--proxytunnel"][..]] {
        let mut args = extra.to_vec();
        args.extend_from_slice(&["--data-binary", &upload, "-o", &out_arg, &url]);
        let o = proxy_curl(c, &args);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o));
        assert!(fs::read(&out).unwrap() == big, "回传内容不一致");
    }
    // 并发连接数超过上限时排队，全部成功
    let many = format!("{url}/[1-120]");
    let o = proxy_curl(
        c,
        &[
            "--parallel",
            "--parallel-immediate",
            "--parallel-max",
            "100",
            &many,
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert_eq!(o.stdout.len(), 120 * "small".len(), "{}", text(&o));
    // 子命令退出码原样返回；找不到命令为 103
    let exit7: &[&str] = if cfg!(windows) {
        &["proxy", "b", "--", "cmd", "/c", "exit", "7"]
    } else {
        &["proxy", "b", "--", "sh", "-c", "exit 7"]
    };
    let o = run(c, exit7);
    assert_eq!(o.status.code(), Some(7), "{}", text(&o));
    assert!(text(&o).contains("no connections"), "{}", text(&o));
    let o = run(c, &["proxy", "b", "--", "acx-no-such-program"]);
    assert_eq!(o.status.code(), Some(103), "{}", text(&o));
    // --no-relay 令牌不能借道
    let o = run(
        &env.server_home,
        &["token", "add", "guest", "--no-relay", "--json"],
    );
    let token = json_of(&o)["token"].as_str().unwrap().to_string();
    let o = run(
        c,
        &[
            "peer",
            "add",
            "g",
            &env.listen,
            "--token",
            &token,
            "--fingerprint",
            &env.fp,
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let o = run(c, &["proxy", "g", "--", "curl", "--version"]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    assert!(text(&o).contains("--no-relay"), "{}", text(&o));
}

/// 新版本提醒：缓存里有更新的版本时 stderr 只提示一次；关闭开关、`--json` 数据不受影响。
/// 缓存是刚写的（未过期），所以不会拉起联网的后台检查。
#[test]
fn update_reminder_once() {
    let home = std::env::temp_dir().join(format!("acx-remind-{}", std::process::id()));
    let _ = fs::remove_dir_all(&home);
    fs::create_dir_all(&home).unwrap();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    fs::write(
        home.join("update-check.json"),
        format!(r#"{{"checked":{now},"latest":"99.0.0"}}"#),
    )
    .unwrap();
    let go = |off: bool| {
        let mut c = Command::new(BIN);
        c.env("AGENT_CLI_X_HOME", &home)
            .args(["peer", "list"])
            .stdin(Stdio::null());
        if off {
            c.env("AGENT_CLI_X_NO_UPDATE_CHECK", "1");
        } else {
            c.env_remove("AGENT_CLI_X_NO_UPDATE_CHECK");
        }
        String::from_utf8_lossy(&c.output().unwrap().stderr).to_string()
    };
    assert!(go(true).is_empty(), "关闭开关后不应提示");
    let first = go(false);
    assert!(
        first.contains("99.0.0 available") && first.contains("upgrade <peer> --latest"),
        "{first}"
    );
    assert!(go(false).is_empty(), "同一版本只提示一次");
    let _ = fs::remove_dir_all(&home);
}

/// 远程开发：exec --stdin、sync 增量同步（含 --delete 与回滚）、forward 端口转发、info 工具清单。
#[test]
fn remote_dev_stdin_sync_forward() {
    let env = setup();
    let c = &env.client_home;
    let base = env.server_home.parent().unwrap().to_path_buf();

    // info：工具清单与 posix 字段总会出现（Linux 上 posix 为 null）
    let info = json_of(&run(c, &["info", "--json", "b"]));
    assert!(info["tools"].is_array(), "{info}");
    assert!(info.get("posix").is_some(), "{info}");
    assert!(info["features"].to_string().contains("sync"), "{info}");

    // exec --stdin：远端命令读到本地文件内容
    let input = base.join("stdin.txt");
    fs::write(&input, "hello stdin\n").unwrap();
    let read_cmd = if cfg!(windows) {
        "$x=[Console]::In.ReadToEnd(); 'got:' + $x.Trim()"
    } else {
        "read x; echo \"got:$x\""
    };
    let o = run(
        c,
        &[
            "exec",
            "b",
            "--stdin",
            &input.display().to_string(),
            read_cmd,
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("got:hello stdin"), "{}", text(&o));
    // 不带 --stdin 时 stdin 仍是空输入，命令不会卡住
    let o = run(c, &["exec", "b", "--timeout", "20", read_cmd]);
    assert!(text(&o).contains("got:"), "{}", text(&o));

    // sync：只传变化的文件，遵守 .gitignore，跳过 .git
    let local = base.join("local-web");
    fs::create_dir_all(local.join("src")).unwrap();
    fs::create_dir_all(local.join("node_modules/x")).unwrap();
    fs::create_dir_all(local.join(".git")).unwrap();
    fs::write(local.join(".git/HEAD"), "ref").unwrap();
    fs::write(local.join(".gitignore"), "node_modules/\n").unwrap();
    fs::write(local.join("src/a.rs"), "a1").unwrap();
    fs::write(local.join("src/b.rs"), "b1").unwrap();
    fs::write(local.join("node_modules/x/i.js"), "nm").unwrap();
    let l = local.display().to_string();
    let o = run(c, &["sync", "b", &l, "proj:web", "--dry-run"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("Would upload 3 files"), "{}", text(&o));
    assert!(!env.ws.join("web").exists(), "dry run 不应写入");
    let o = run(c, &["sync", "b", &l, "proj:web"]);
    assert!(text(&o).contains("3 uploaded"), "{}", text(&o));
    assert_eq!(
        fs::read_to_string(env.ws.join("web/src/a.rs")).unwrap(),
        "a1"
    );
    assert!(!env.ws.join("web/node_modules").exists());
    assert!(!env.ws.join("web/.git").exists());
    let o = run(c, &["sync", "b", &l, "proj:web"]);
    assert!(
        text(&o).contains("up to date (3 files unchanged)"),
        "{}",
        text(&o)
    );

    // 改一个、删一个：本地删掉的 --delete 跟着删；对端新建的文件和被忽略的构建产物保留
    fs::write(local.join("src/a.rs"), "a2").unwrap();
    fs::remove_file(local.join("src/b.rs")).unwrap();
    fs::write(local.join(".gitignore"), "node_modules/\ntarget/\n").unwrap();
    fs::write(env.ws.join("web/src/extra.rs"), "x").unwrap();
    fs::create_dir_all(env.ws.join("web/target")).unwrap();
    fs::write(env.ws.join("web/target/out.bin"), "bin").unwrap();
    let o = run(c, &["sync", "--json", "b", &l, "proj:web", "--delete"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(v["uploaded"], 2, "{v}");
    assert_eq!(v["deleted"], 1, "{v}");
    assert_eq!(v["ahead"], serde_json::json!(["src/extra.rs"]), "{v}");
    let op = v["op_id"].as_str().unwrap().to_string();
    let read = |p: &Path| fs::read_to_string(p).unwrap();
    assert_eq!(read(&env.ws.join("web/src/a.rs")), "a2");
    assert!(!env.ws.join("web/src/b.rs").exists());
    assert!(
        env.ws.join("web/src/extra.rs").exists(),
        "对端新建的文件不应删除"
    );
    assert!(
        env.ws.join("web/target/out.bin").exists(),
        "本地忽略的目录不应删除"
    );
    // --pull 取回对端的改动（被忽略的 target/ 不取）
    let o = run(c, &["sync", "b", &l, "proj:web", "--pull"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("1 downloaded"), "{}", text(&o));
    assert_eq!(read(&local.join("src/extra.rs")), "x");
    assert!(!local.join("target").exists());
    // 只有一侧改过：推送不覆盖对端的改动，提示用 --pull
    fs::write(env.ws.join("web/src/extra.rs"), "x2").unwrap();
    let o = run(c, &["sync", "b", &l, "proj:web"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("--pull"), "{}", text(&o));
    assert_eq!(read(&env.ws.join("web/src/extra.rs")), "x2");
    // 两侧都改过：冲突，什么都不改（退出码 105）；dry run 列出冲突
    fs::write(local.join("src/extra.rs"), "x-local").unwrap();
    let o = run(c, &["sync", "b", &l, "proj:web"]);
    assert_eq!(o.status.code(), Some(105), "{}", text(&o));
    assert!(
        text(&o).contains("src/extra.rs (changed on both sides)"),
        "{}",
        text(&o)
    );
    assert_eq!(read(&env.ws.join("web/src/extra.rs")), "x2");
    let o = run(c, &["sync", "b", &l, "proj:web", "--pull", "--dry-run"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("! src/extra.rs"), "{}", text(&o));
    // --pull --force 以对端为准，本地被覆盖的文件有备份
    let o = run(
        c,
        &["sync", "--json", "b", &l, "proj:web", "--pull", "--force"],
    );
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    let v = json_of(&o);
    assert_eq!(read(&local.join("src/extra.rs")), "x2");
    let backup = Path::new(v["backup"].as_str().unwrap()).join("src/extra.rs");
    assert_eq!(read(&backup), "x-local");
    let o = run(c, &["sync", "b", &l, "proj:web"]);
    assert!(text(&o).contains("up to date"), "{}", text(&o));
    // 一次回滚撤销那次推送的全部上传与删除
    let o = run(c, &["rollback", "b", &op]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert_eq!(read(&env.ws.join("web/src/a.rs")), "a1");
    assert!(env.ws.join("web/src/b.rs").exists());
    // exec --out：stdout 完整写入本地文件，屏幕上只有一行汇总
    let out = base.join("out.txt");
    let o = run(
        c,
        &[
            "exec",
            "b",
            "--out",
            &out.display().to_string(),
            "echo one; echo two",
        ],
    );
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(o.stdout.is_empty(), "{}", text(&o));
    assert!(text(&o).contains("(2 lines"), "{}", text(&o));
    assert_eq!(read(&out).lines().collect::<Vec<_>>(), ["one", "two"]);
    let o = run(
        c,
        &[
            "exec",
            "--json",
            "b",
            "--out",
            &out.display().to_string(),
            "echo three",
        ],
    );
    let v = json_of(&o);
    assert_eq!(v["out_lines"], 1, "{v}");
    assert_eq!(v["stdout"], "", "{v}");
    assert_eq!(read(&out).trim(), "three");
    // 黑名单里的文件跳过并报告；目标目录本身无权限时直接拒绝（docs 只读）
    fs::write(local.join(".env"), "K=V").unwrap();
    let o = run(c, &["sync", "b", &l, "proj:web"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert!(text(&o).contains("skipped 1 files"), "{}", text(&o));
    assert!(text(&o).contains(".env"), "{}", text(&o));
    let o = run(c, &["sync", "b", &l, "proj:docs/web"]);
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    // 变更列表有上限，给出总数
    let many = base.join("many");
    fs::create_dir_all(&many).unwrap();
    for i in 0..40 {
        fs::write(many.join(format!("f{i:02}.txt")), "x").unwrap();
    }
    let o = run(c, &["sync", "b", &many.display().to_string(), "proj:many"]);
    assert!(text(&o).contains("... 10 more"), "{}", text(&o));
    assert_eq!(text(&o).lines().filter(|l| l.starts_with("+ ")).count(), 30);

    // forward：本机端口 → 对端回环端口
    assert!(
        Command::new("curl").arg("--version").output().is_ok(),
        "该测试需要 curl"
    );
    let (origin, _) = origin_server();
    let local_port = free_port().to_string();
    let spec = format!("{local_port}:{origin}");
    let url = format!("http://127.0.0.1:{local_port}/");
    let o = run(c, &["forward", "b", &spec, "--", "curl", "-sS", &url]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout), "small");
    assert!(text(&o).contains("1 connections"), "{}", text(&o));
    // 没有服务在监听：提示一次，命令照常运行（这里 curl 失败）
    let dead = free_port();
    let spec = format!("{local_port}:{dead}");
    let o = run(c, &["forward", "b", &spec, "--", "curl", "-sS", &url]);
    assert_ne!(o.status.code(), Some(0), "{}", text(&o));
    assert_eq!(
        text(&o).matches("nothing is listening").count(),
        1,
        "{}",
        text(&o)
    );
    let o = run(c, &["forward", "b", "70000"]);
    assert_eq!(o.status.code(), Some(110), "{}", text(&o));
    drop(env);

    // 关闭 port_forward 后拒绝（102）
    let env = setup_options(false, &[("port_forward = true", "port_forward = false")]);
    let o = run(
        &env.client_home,
        &["forward", "b", "1234", "--", "curl", "--version"],
    );
    assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    assert!(text(&o).contains("port_forward = true"), "{}", text(&o));
}

/// Windows：--shell bash 用 Git Bash（不是 WSL）；posix_tools = "full" 时 pwsh 里的 ls 是 POSIX 程序。
#[cfg(windows)]
#[test]
fn windows_posix_tools_and_bash() {
    let env = setup_options(
        false,
        &[("posix_tools = \"path\"", "posix_tools = \"full\"")],
    );
    let c = &env.client_home;
    let info = json_of(&run(c, &["info", "--json", "b"]));
    if info["bash"].is_string() {
        let o = run(c, &["exec", "b", "--shell", "bash", "uname -o"]);
        assert_eq!(o.status.code(), Some(0), "{}", text(&o));
        assert!(text(&o).contains("Msys"), "{}", text(&o));
    }
    if info["posix"].is_null() {
        eprintln!("no POSIX tools on this machine; skipping alias checks");
        return;
    }
    assert_eq!(info["posix"]["mode"], "full", "{info}");
    // ls -d 是 POSIX 写法；失败时退出码照常传回
    let o = run(c, &["exec", "b", "ls -d src"]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o));
    assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "src");
    let o = run(c, &["exec", "b", "ls acx-missing-dir"]);
    assert_ne!(o.status.code(), Some(0), "{}", text(&o));
    // 预热 shell 与后台任务同样生效
    let o = run(c, &["exec", "b", "--json", "--detach", "ls -d src"]);
    let id = json_of(&o)["job_id"].as_str().unwrap().to_string();
    let deadline = Instant::now() + Duration::from_secs(15);
    let logs = loop {
        let o = run(c, &["job", "logs", "b", &id]);
        if String::from_utf8_lossy(&o.stdout).contains("src") || Instant::now() > deadline {
            break text(&o);
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    assert!(logs.contains("src"), "{logs}");
    let o = run(c, &["peer", "list"]);
    assert!(text(&o).contains("+posix"), "{}", text(&o));
}

/// Linux：exec 拿到登录 shell 的环境（`~/.bashrc` 里 nvm 一类的设置），serve 自己设置的变量不被覆盖。
#[cfg(unix)]
#[test]
fn login_env_reaches_exec() {
    let home = std::env::temp_dir().join(format!("acx-login-home-{}", std::process::id()));
    fs::create_dir_all(&home).unwrap();
    // 交互段之后的设置（nvm 安装器的写法）也要生效
    fs::write(
        home.join(".bashrc"),
        "case $- in *i*) ;; *) return;; esac\nexport ACX_LOGIN_TEST=from-bashrc\nexport CI=from-bashrc\necho noise\n",
    )
    .unwrap();
    fs::write(home.join(".bash_profile"), ". ~/.bashrc\n").unwrap();
    let h = home.display().to_string();
    let env = setup_full(false, &[], &[("HOME", &h), ("SHELL", "/bin/bash")]);
    let deadline = Instant::now() + Duration::from_secs(15);
    let out = loop {
        let o = run(
            &env.client_home,
            &["exec", "b", "echo \"$ACX_LOGIN_TEST/$CI\""],
        );
        let t = String::from_utf8_lossy(&o.stdout).to_string();
        if t.contains("from-bashrc") || Instant::now() > deadline {
            break t;
        }
        std::thread::sleep(Duration::from_millis(300));
    };
    assert_eq!(out.trim(), "from-bashrc/1");
    let _ = fs::remove_dir_all(&home);
}

/// 启动一个 hub，返回进程守卫、`hub join` 的参数（地址、密钥、指纹）。
fn start_hub(base: &Path, port: u16) -> (ServerGuard, Vec<String>) {
    let home = base.to_path_buf();
    let child = Command::new(BIN)
        .args(["hub", "serve", "--listen", &format!("127.0.0.1:{port}")])
        .env("AGENT_CLI_X_HOME", &home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let guard = ServerGuard {
        child,
        // 目录由测试环境（Env）统一清理；这里给一个不存在的路径
        base: home.join("unused"),
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "hub 未启动");
        std::thread::sleep(Duration::from_millis(50));
    }
    let o = run(&home, &["hub", "invite", "--port", &port.to_string()]);
    assert!(o.status.success(), "{}", text(&o));
    let line = String::from_utf8(o.stdout).unwrap();
    let words: Vec<&str> = line.split_whitespace().collect();
    assert_eq!(&words[..3], ["agent-cli-x", "hub", "join"], "{line}");
    // invite 给出的是局域网地址，测试只监听回环
    let mut join = vec![
        "hub".to_string(),
        "join".into(),
        format!("127.0.0.1:{port}"),
    ];
    join.extend(words[4..].iter().map(|s| s.to_string()));
    (guard, join)
}

/// 改写客户端登记的地址，模拟对端换了 IP。
fn set_registered_addr(home: &Path, from: &str, to: &str) {
    let p = home.join("peers.toml");
    let t = fs::read_to_string(&p).unwrap();
    assert!(t.contains(from), "{t}");
    fs::write(&p, t.replace(from, to)).unwrap();
}

#[test]
fn hub_finds_moved_peer() {
    let env = setup();
    let c = &env.client_home;
    let hub_home = env.server_home.parent().unwrap().join("hub-home");
    let hub_port = free_port();
    let (hub, join) = start_hub(&hub_home, hub_port);
    let join: Vec<&str> = join.iter().map(String::as_str).collect();
    let dead = format!("127.0.0.1:{}", free_port());

    // 没加入 hub：行为不变，也不多说
    set_registered_addr(c, &env.listen, &dead);
    let o = run(c, &["info", "b"]);
    assert_eq!(o.status.code(), Some(100), "{}", text(&o));
    assert!(!text(&o).contains("hub"), "{}", text(&o));
    assert_eq!(run(c, &["hub", "status"]).status.code(), Some(109));

    // 密钥错误、不带指纹：不保存
    let mut bad = join.clone();
    let wrong = "0".repeat(48);
    let k = bad.iter().position(|a| *a == "--key").unwrap() + 1;
    bad[k] = &wrong;
    assert_eq!(run(c, &bad).status.code(), Some(101));
    assert_eq!(
        run(c, &["hub", "join", join[2], "--key", &wrong])
            .status
            .code(),
        Some(106)
    );
    assert!(!c.join("hub.toml").exists());

    let o = run(c, &join);
    assert!(o.status.success(), "{}", text(&o));
    // 已加入的机器也能给出同一条加入命令，且不会因此在本机生成 hub 文件
    let o = run(c, &["hub", "invite"]);
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        format!("agent-cli-x {}", join.join(" "))
    );
    assert!(!c.join("hub").exists());
    // 对端还没上报：保留原错误并说明原因
    let o = run(c, &["info", "b"]);
    assert_eq!(o.status.code(), Some(100), "{}", text(&o));
    assert!(text(&o).contains("no record"), "{}", text(&o));

    // 对端加入 hub，serve 不重启即上报（测试只监听回环，用 --advertise 指定地址）
    let mut with_addr = join.clone();
    with_addr.extend(["--advertise", &env.listen]);
    let o = run(&env.server_home, &with_addr);
    assert!(o.status.success(), "{}", text(&o));
    let deadline = Instant::now() + Duration::from_secs(25);
    loop {
        let v = json_of(&run(&env.server_home, &["hub", "status", "--json"]));
        if v["registered"] == true {
            assert_eq!(v["addrs"][0], env.listen.as_str(), "{v}");
            break;
        }
        assert!(Instant::now() < deadline, "{}", serve_log(&env.server_home));
        std::thread::sleep(Duration::from_millis(300));
    }

    // 旧地址连不上：找回、执行一次、更新登记；提示只在 stderr
    let o = run(c, &["exec", "b", "echo moved-ok"]);
    assert!(o.status.success(), "{}", text(&o));
    let out = String::from_utf8_lossy(&o.stdout);
    assert_eq!(out.matches("moved-ok").count(), 1, "{out}");
    assert!(!out.contains("->"), "{out}");
    let note = format!("b moved {dead} -> {}", env.listen);
    assert!(text(&o).contains(&note), "{}", text(&o));
    let o = run(c, &["info", "b"]);
    assert!(
        o.status.success() && !text(&o).contains("moved"),
        "{}",
        text(&o)
    );

    // 旧地址被另一台机器占用（这里用 hub 自己的端口充当，证书不同）：同样找回
    set_registered_addr(c, &env.listen, join[2]);
    let o = run(c, &["info", "@all"]);
    assert!(
        o.status.success() && text(&o).contains("b moved"),
        "{}",
        text(&o)
    );

    // 用户明确给出的地址不通时如实报错，不替换成 hub 的地址
    let o = run(c, &["peer", "set", "b", "--addr", &dead]);
    assert_eq!(o.status.code(), Some(100), "{}", text(&o));
    assert!(fs::read_to_string(c.join("peers.toml"))
        .unwrap()
        .contains(&env.listen));
    // 只换 token 时地址失效：一并修正
    set_registered_addr(c, &env.listen, &dead);
    let token = cfg_token(&env.server_home.join("config.toml"));
    let o = run(c, &["peer", "set", "b", "--token", &token]);
    assert!(o.status.success(), "{}", text(&o));
    let peers = fs::read_to_string(c.join("peers.toml")).unwrap();
    assert!(
        peers.contains(&env.listen) && !peers.contains(&dead),
        "{peers}"
    );

    // hub 停掉：地址没变的对端照常使用；需要找回时保留原来的退出码并说明 hub 不可用
    drop(hub);
    assert!(run(c, &["info", "b"]).status.success());
    set_registered_addr(c, &env.listen, &dead);
    let o = run(c, &["info", "b"]);
    assert_eq!(o.status.code(), Some(100), "{}", text(&o));
    assert!(text(&o).contains("address lookup failed"), "{}", text(&o));

    // hub 重启后记录仍在
    let (_hub, _) = start_hub(&hub_home, hub_port);
    let o = run(c, &["info", "b"]);
    assert!(o.status.success(), "{}", text(&o));
}

#[test]
fn hub_relay_without_direct_route() {
    let env = setup();
    let (s, c) = (&env.server_home, &env.client_home);
    let home = s.parent().unwrap().join("relay-home");
    let port = free_port();
    let (hub, join) = start_hub(&home, port);
    let invite = run(
        &home,
        &[
            "hub",
            "invite",
            "--host",
            "hub.example.org",
            "--port",
            "443",
            "--json",
        ],
    );
    assert!(json_of(&invite)["join"]
        .as_str()
        .unwrap()
        .starts_with("agent-cli-x hub join hub.example.org:443 "));
    let mut join: Vec<&str> = join.iter().map(String::as_str).collect();
    assert!(run(c, &join).status.success());
    join.push("--relay");
    assert!(run(s, &join).status.success());
    let wait = |online: bool| {
        let deadline = Instant::now() + Duration::from_secs(25);
        loop {
            let v = json_of(&run(s, &["hub", "status", "--json"]));
            // serve 只监听回环，不报地址，控制连接独立有效。
            assert_eq!(v["registered"], false, "{v}");
            if v["relay_online"] == online && v["relay_enabled"] == online {
                break;
            }
            assert!(Instant::now() < deadline, "{v} {}", serve_log(s));
            std::thread::sleep(Duration::from_millis(200));
        }
    };
    wait(true);
    assert!(json_of(&run(c, &["info", "b", "--json"]))["via_hub"].is_null());
    let dead = format!("127.0.0.1:{}", free_port());
    set_registered_addr(c, &env.listen, &dead);
    let o = run(c, &["exec", "b", "echo relay-ok"]);
    assert!(o.status.success(), "{} {}", text(&o), serve_log(s));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout)
            .matches("relay-ok")
            .count(),
        1
    );
    assert!(fs::read_to_string(c.join("peers.toml"))
        .unwrap()
        .contains(&dead));

    // 仅凭接入密钥无法配对，错误令牌不会覆盖登记。
    let pair = [
        "peer",
        "add",
        "via",
        "hub://",
        "--token",
        "bad",
        "--fingerprint",
        &env.fp,
    ];
    assert_eq!(run(c, &pair[..6]).status.code(), Some(106));
    let mut malformed = pair;
    malformed[7] = "invalid";
    assert_eq!(run(c, &malformed).status.code(), Some(106));
    let o = run(c, &pair);
    assert_eq!(o.status.code(), Some(101), "{}", text(&o));
    let token = cfg_token(&s.join("config.toml"));
    let mut pair = pair;
    pair[5] = &token;
    let o = run(c, &pair);
    assert!(o.status.success(), "{}", text(&o));

    let data: Vec<u8> = (0..512 * 1024).map(|n| (n % 251) as u8).collect();
    let src = c.join("payload.bin");
    let dst = c.join("copied.bin");
    fs::write(&src, &data).unwrap();
    let o = run(c, &["put", "via", src.to_str().unwrap(), "proj:relay.bin"]);
    assert!(o.status.success(), "{}", text(&o));
    let o = run(c, &["get", "via", "proj:relay.bin", dst.to_str().unwrap()]);
    assert!(o.status.success(), "{}", text(&o));
    assert!(fs::read(&dst).unwrap() == data);
    assert_eq!(
        run(c, &["read", "via", "proj:secrets/token.txt"])
            .status
            .code(),
        Some(102)
    );
    let o = run(c, &["info", "@all", "--json"]);
    assert!(o.status.success(), "{}", text(&o));
    let many = json_of(&o);
    let peers = many.as_array().unwrap();
    assert_eq!(peers.len(), 2);
    assert!(peers.iter().all(|p| p["info"]["via_hub"] == true));
    let (origin, _) = origin_server();
    let local = free_port();
    let spec = format!("{local}:{origin}");
    let url = format!("http://127.0.0.1:{local}/");
    let o = run(
        c,
        &[
            "forward",
            "via",
            &spec,
            "--",
            "curl",
            "-sS",
            "--max-time",
            "10",
            &url,
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(o.stdout, b"small");

    drop(hub);
    let (_hub, _) = start_hub(&home, port);
    wait(true);
    assert!(run(c, &["info", "via"]).status.success());
    assert!(run(c, &["peer", "set", "b", "--addr", "hub://"])
        .status
        .success());
    assert!(json_of(&run(c, &["info", "b", "--json"]))["via_hub"] == true);
    assert!(run(c, &["peer", "set", "b", "--addr", &env.listen])
        .status
        .success());
    assert!(json_of(&run(c, &["info", "b", "--json"]))["via_hub"].is_null());
    assert!(run(s, &["hub", "relay", "off"]).status.success());
    wait(false);
    assert_eq!(run(c, &["info", "via"]).status.code(), Some(100));
    assert!(run(s, &["hub", "relay", "on"]).status.success());
    wait(true);
    assert!(run(c, &["hub", "leave"]).status.success());
    assert_eq!(run(c, &["info", "via"]).status.code(), Some(109));
}

#[test]
#[ignore = "requires a deployed WebSocket Hub and its join key file"]
fn hosted_websocket_hub_relay() {
    let url = std::env::var("ACX_TEST_HUB_URL").expect("set ACX_TEST_HUB_URL to wss://host");
    let key_file = std::env::var_os("ACX_TEST_HUB_KEY_FILE").expect("set ACX_TEST_HUB_KEY_FILE");
    let env = setup();
    let (server, caller) = (&env.server_home, &env.client_home);
    let join = |home: &Path, key: Stdio, options: &[&str]| {
        Command::new(BIN)
            .args(["hub", "join", &url, "--key", "-"])
            .args(options)
            .env("AGENT_CLI_X_HOME", home)
            .env("AGENT_CLI_X_NO_UPDATE_CHECK", "1")
            .stdin(key)
            .output()
            .unwrap()
    };
    let wrong_key = caller.join("wrong-hub-key");
    fs::write(&wrong_key, "incorrect-cloud-hub-key\n").unwrap();
    let bad = join(caller, fs::File::open(wrong_key).unwrap().into(), &[]);
    assert_eq!(bad.status.code(), Some(101), "{}", text(&bad));
    assert!(!caller.join("hub.toml").exists());
    for (home, options) in [
        (caller, &[][..]),
        (server, &["--relay", "--advertise", &env.listen][..]),
    ] {
        let o = join(home, fs::File::open(&key_file).unwrap().into(), options);
        assert!(o.status.success(), "{}", text(&o));
    }
    let deadline = Instant::now() + Duration::from_secs(40);
    loop {
        let status = json_of(&run(server, &["hub", "status", "--json"]));
        if status["relay_online"] == true && status["registered"] == true {
            assert_eq!(status["addrs"][0], env.listen);
            break;
        }
        assert!(Instant::now() < deadline, "{status} {}", serve_log(server));
        std::thread::sleep(Duration::from_millis(500));
    }

    let pair = |token: &str| {
        run(
            caller,
            &[
                "peer",
                "add",
                "via",
                "hub://",
                "--token",
                token,
                "--fingerprint",
                &env.fp,
            ],
        )
    };
    let bad = pair("wrong-peer-token");
    assert_eq!(bad.status.code(), Some(101), "{}", text(&bad));
    let paired = pair(&cfg_token(&server.join("config.toml")));
    assert!(paired.status.success(), "{}", text(&paired));
    let info = json_of(&run(caller, &["info", "via", "--json"]));
    assert_eq!(info["via_hub"], true);
    let o = run(caller, &["exec", "via", "echo websocket-relay-ok"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        "websocket-relay-ok"
    );

    let data: Vec<u8> = (0..2 * 1024 * 1024).map(|n| (n % 251) as u8).collect();
    let src = caller.join("payload.bin");
    let dst = caller.join("copied.bin");
    fs::write(&src, &data).unwrap();
    for args in [
        ["put", "via", src.to_str().unwrap(), "proj:relay.bin"],
        ["get", "via", "proj:relay.bin", dst.to_str().unwrap()],
    ] {
        let o = run(caller, &args);
        assert!(o.status.success(), "{}", text(&o));
    }
    assert!(fs::read(&dst).unwrap() == data);

    let (origin, _) = origin_server();
    let local = free_port();
    let spec = format!("{local}:{origin}");
    let forwarded = format!("http://127.0.0.1:{local}/");
    let o = run(
        caller,
        &[
            "forward",
            "via",
            &spec,
            "--",
            "curl",
            "-sS",
            "--max-time",
            "10",
            &forwarded,
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(o.stdout, b"small");

    let off = run(server, &["hub", "relay", "off"]);
    assert!(off.status.success(), "{}", text(&off));
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let status = json_of(&run(server, &["hub", "status", "--json"]));
        if status["relay_online"] == false {
            break;
        }
        assert!(Instant::now() < deadline, "{status} {}", serve_log(server));
        std::thread::sleep(Duration::from_millis(500));
    }
    let o = run(caller, &["info", "via"]);
    assert_eq!(o.status.code(), Some(100), "{}", text(&o));
}

fn check_denial_audit(s: &Path, c: &Path) {
    let input = c.join("check-denial.txt");
    let file = input.to_str().unwrap();
    fs::write(
        &input,
        "# check\r\n\r\nprint(row['audit-private-marker'].date())\r\n",
    )
    .unwrap();
    for args in [
        &["exec", "guest", "--script", file][..],
        &["exec", "guest", "--stdin", file, "python3 -"],
        &["exec", "guest", "--detach", "--script", file, "--json"],
    ] {
        let o = run(c, args);
        let response = text(&o);
        assert_eq!(o.status.code(), Some(102), "{response}");
        assert!(
            response.contains("host time or time zone query denied"),
            "{response}"
        );
        for private in ["diagnostic", "date_call", "date()", "audit-private-marker"] {
            assert!(!response.contains(private), "{response}");
        }
    }
    let audit: String = fs::read_dir(s.join("audit"))
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect();
    assert!(!audit.contains("audit-private-marker"));
    let mut found = Vec::new();
    for line in audit.lines() {
        let row: serde_json::Value = serde_json::from_str(line).unwrap();
        let detail = &row["detail"];
        let d = &detail["diagnostic"];
        if d["rule"] == "date_call" {
            assert_eq!(row["ok"], false);
            assert!(detail.get("cmd").is_none());
            assert_eq!(d["line"], 3);
            assert_eq!(d["snippet"], ".date()");
            if row["op"] == "denied" {
                assert_eq!(detail["path"], "/v1/jobs/start");
            }
            found.push(format!(
                "{}:{}",
                row["op"].as_str().unwrap(),
                d["source"].as_str().unwrap()
            ));
        }
    }
    found.sort();
    assert_eq!(found, ["denied:command", "exec:command", "exec:stdin"]);
}

#[test]
fn restricted_project_token() {
    let env = setup_options(false, &[
        ("net_proxy = false", "net_proxy = true"),
        ("[policy]", "[policy.profiles.export]\nworkspace = \"proj\"\nupload = false\ndownload = true\n[policy]"),
    ]);
    let (s, c) = (&env.server_home, &env.client_home);
    let ok = |home: &Path, args: &[&str]| {
        let o = run(home, args);
        assert!(o.status.success(), "{args:?}: {}", text(&o));
        o
    };
    let deny = |args: &[&str]| {
        let o = run(c, args);
        assert_eq!(o.status.code(), Some(102), "{args:?}: {}", text(&o));
    };
    let issued = json_of(&ok(
        s,
        &["token", "add", "guest", "--restricted", "--code", "--json"],
    ));
    assert_eq!(issued["restricted"]["workspace"], "proj");
    assert_eq!(issued["restricted"]["preset"], "strict");
    assert_eq!(issued["restricted"]["read_project_env"], false);
    assert!(issued["expires"].is_string());
    // Temp paths may use /var symlinks on macOS or short names on Windows.
    assert_eq!(
        fs::canonicalize(issued["workspace_path"].as_str().unwrap()).unwrap(),
        fs::canonicalize(&env.ws).unwrap()
    );
    let invite = issued["pair_command"].as_str().unwrap();
    assert!(invite.starts_with("agent-cli-x peer add restricted-"));
    assert!(!invite.contains(issued["workspace_path"].as_str().unwrap()));
    let disk = fs::read_to_string(s.join("tokens.toml")).unwrap();
    assert!(disk.contains("restricted:"));
    let pair = |v: &serde_json::Value| {
        let o = run(
            c,
            &[
                "peer",
                "add",
                "guest",
                &env.listen,
                "--token",
                v["token"].as_str().unwrap(),
                "--fingerprint",
                &env.fp,
            ],
        );
        assert!(o.status.success(), "{}", text(&o));
    };
    pair(&issued);
    assert!(!run(
        s,
        &[
            "policy",
            "lock",
            "guest",
            "network",
            "--reason",
            "test policy"
        ]
    )
    .status
    .success());
    let policy = |args: &[&str]| {
        let mut cmd = vec!["policy"];
        cmd.extend_from_slice(args);
        cmd.push("--json");
        json_of(&ok(s, &cmd))
    };
    assert_eq!(policy(&["status", "guest"])["effective"]["download"], false);
    assert_eq!(
        policy(&[
            "grant",
            "guest",
            "download",
            "--ttl",
            "2m",
            "--reason",
            "ticket one"
        ])["effective"]["download"],
        true
    );
    assert_eq!(
        json_of(&ok(c, &["info", "guest", "--json"]))["download"],
        true
    );
    policy(&["revoke", "guest", "download", "--reason", "done"]);
    assert_eq!(
        json_of(&ok(c, &["info", "guest", "--json"]))["download"],
        false
    );
    policy(&["lock", "guest", "exec", "--reason", "maintenance"]);
    deny(&["exec", "guest", "echo denied"]);
    policy(&[
        "unlock",
        "guest",
        "exec",
        "--ttl",
        "2m",
        "--reason",
        "temporary check",
    ]);
    ok(c, &["exec", "guest", "echo allowed"]);
    policy(&["revoke", "guest", "exec", "--reason", "check done"]);
    deny(&["exec", "guest", "echo denied"]);
    assert!(
        policy(&["history", "guest"])["events"]
            .as_array()
            .unwrap()
            .len()
            >= 5
    );
    ok(
        s,
        &[
            "token",
            "set",
            "guest",
            "--restricted",
            "--workspace",
            "proj",
        ],
    );
    let cached = || json_of(&ok(c, &["peer", "list", "guest", "--json"]))[0].clone();
    assert_eq!(cached()["restricted"], true);
    assert_eq!(cached()["default_workspace"], "proj");
    assert!(text(&ok(c, &["peer", "list", "restricted"])).contains("restricted(proj)"));
    let info = json_of(&ok(c, &["info", "guest", "--json"]));
    assert_eq!(info["restricted"], true);
    assert_eq!(info["preset"], "strict");
    assert_eq!(info["read_project_env"], false);
    assert_eq!(info["net_proxy"], false);
    assert_eq!(info["port_forward"], false);
    for k in [
        "hostname",
        "node_id",
        "node_name",
        "started",
        "exec_user",
        "pid",
        "tools",
        "registered_caller",
    ] {
        assert!(info.get(k).is_none(), "{info}");
    }
    assert!(info["workspaces"][0].get("path").is_none());
    assert!(text(&ok(c, &["info", "guest"])).contains("restricted"));
    check_denial_audit(s, c);
    ok(c, &["exec", "guest", "echo hello"]);
    let write = text(&ok(
        c,
        &["write", "guest", "sample.txt", "--content", "Get-Date"],
    ));
    assert!(write.contains("op_id=") && write.contains("requires owner"));
    assert!(!write.contains("rollback"));
    let search = if cfg!(windows) {
        "Select-String 'Get-Date' sample.txt"
    } else {
        "grep 'Get-Date' sample.txt"
    };
    assert!(text(&ok(c, &["exec", "guest", search])).contains("Get-Date"));
    assert!(text(&ok(c, &["exec", "guest", "echo 'date'"])).contains("date"));
    if cfg!(windows) {
        deny(&["exec", "guest", "Write-Output (Get-Date)"]);
        deny(&[
            "exec",
            "guest",
            "Invoke-Command -ComputerName dummy { Get-Date; Get-TimeZone }; Get-Date",
        ]);
    } else {
        deny(&["exec", "guest", "echo \"$(date)\""]);
    }
    ok(c, &["read", "guest", "src/main.rs"]);
    // A hard deny in the service configuration still wins.
    deny(&["read", "guest", ".env"]);
    deny(&["exec", "guest", "cat .env"]);
    for cmd in [
        "date",
        "node -p 'Date()'",
        "python -c 'import time; print(time.asctime())'",
        "timedatectl",
        "Get-Date",
        "Get-TimeZone",
        "hostname",
        "ipconfig",
        "cat /etc/localtime",
    ] {
        deny(&["exec", "guest", cmd]);
    }
    deny(&["exec", "guest", "--detach", "date"]);
    for cmd in [
        "cd /root",
        "ls /root",
        "cat .sshctl/servers.json",
        "echo x > /root/blocked",
    ] {
        deny(&["exec", "guest", cmd]);
        deny(&["exec", "guest", "--detach", cmd]);
    }
    deny(&["exec", "guest", "--env", "DIR=/root", "echo test"]);
    ok(
        c,
        &[
            "exec",
            "guest",
            "--env",
            "SSHCTL_CONFIG=/root/.sshctl/servers.json",
            "echo test",
        ],
    );
    deny(&[
        "exec",
        "guest",
        "--env",
        "HTTPS_PROXY=http://invalid",
        "echo hello",
    ]);
    deny(&["exec", "guest", "echo before > blocked.txt; date"]);
    assert!(!env.ws.join("blocked.txt").exists());
    let input = env.ws.join("check.txt");
    fs::write(&input, "echo safe\ndate\n").unwrap();
    let file = input.to_str().unwrap();
    deny(&["exec", "guest", "--script", file]);
    deny(&["exec", "guest", "--stdin", file, "bash"]);
    fs::write(&input, "ls /root").unwrap();
    deny(&["exec", "guest", "--script", file]);
    deny(&["exec", "guest", "--stdin", file, "bash"]);
    fs::create_dir_all(env.ws.join(".sshctl")).unwrap();
    fs::write(env.ws.join(".sshctl/servers.json"), "private-marker").unwrap();
    fs::write(env.ws.join(".env.example"), "template").unwrap();
    deny(&["read", "guest", ".sshctl/servers.json"]);
    deny(&[
        "write",
        "guest",
        ".sshctl/servers.json",
        "--content",
        "replace",
    ]);
    assert_eq!(
        fs::read_to_string(env.ws.join(".sshctl/servers.json")).unwrap(),
        "private-marker"
    );
    ok(c, &["read", "guest", ".env.example"]);
    ok(c, &["read", "b", ".sshctl/servers.json"]);
    fs::write(env.ws.join("timezone"), "private-marker").unwrap();
    deny(&["read", "guest", "timezone"]);
    deny(&["read", "guest", "secrets/token.txt"]);
    assert!(!text(&ok(c, &["ls", "guest", "."])).contains("timezone"));
    assert_eq!(
        run(c, &["grep", "guest", "private-marker"]).status.code(),
        Some(1)
    );
    let target = env.ws.join("received.txt");
    let dest = target.to_str().unwrap();
    deny(&["get", "guest", "src/main.rs", dest]);
    let uploaded = json_of(&ok(c, &["put", "guest", file, "copy.txt", "--json"]));
    assert!(!uploaded["op_id"].as_str().unwrap().contains('-'));
    assert_eq!(uploaded["can_rollback"], false);
    deny(&["rollback", "guest", uploaded["op_id"].as_str().unwrap()]);
    deny(&["proxy", "guest", "--", "unused"]);
    deny(&["forward", "guest", "8731", "--", "unused"]);
    for via in ["auto", "proxy", "peer"] {
        deny(&[
            "fetch",
            "guest",
            "http://127.0.0.1:1/",
            "--via",
            via,
            "--out",
            dest,
        ]);
    }
    deny(&["desktop", "windows", "guest"]);
    deny(&["restart", "guest"]);
    let start = |peer| json_of(&ok(c, &["exec", peer, "--detach", "--json", "echo job"]));
    let other = start("b");
    let other_id = other["job_id"].as_str().unwrap();
    deny(&["job", "logs", "guest", other_id]);
    deny(&["job", "kill", "guest", other_id]);
    let own = start("guest");
    let id = own["job_id"].as_str().unwrap();
    assert!(!id.contains('-'));
    ok(c, &["job", "logs", "guest", id, "--follow"]);
    let jobs = json_of(&ok(c, &["job", "list", "guest", "--json"]));
    assert_eq!(jobs["jobs"].as_array().unwrap().len(), 1);
    assert_eq!(jobs["jobs"][0]["id"], id);
    for k in ["owner", "started", "ended", "pid"] {
        assert!(jobs["jobs"][0].get(k).is_none());
    }
    ok(
        s,
        &["token", "set", "guest", "--profile", "export", "--no-relay"],
    );
    wait_code(c, &["get", "guest", "src/main.rs", dest], 0);
    assert_eq!(
        fs::read(&target).unwrap(),
        fs::read(env.ws.join("src/main.rs")).unwrap()
    );
    deny(&["put", "guest", file, "another.txt"]);
    ok(s, &["token", "set", "guest", "--allow-relay"]);
    assert!(json_of(&ok(s, &["token", "list", "--json"]))[1]["restricted"]["download"] == true);
    let rotated = json_of(&ok(s, &["token", "rotate", "guest", "--json"]));
    assert_eq!(rotated["restricted"]["download"], true);
    wait_code(c, &["info", "guest"], 101);
    ok(c, &["peer", "remove", "guest"]);
    pair(&rotated);
    deny(&["exec", "guest", "date"]);
    deny(&["job", "logs", "guest", id]);
    ok(s, &["token", "set", "guest", "--unrestricted"]);
    wait_code(c, &["read", "guest", "timezone"], 0);
    ok(c, &["info", "guest"]);
    assert!(cached()["node_name"].is_string());
    assert!(cached()["node_id"].is_string());
    assert!(cached().get("restricted").is_none());
    ok(
        s,
        &[
            "token",
            "set",
            "guest",
            "--restricted",
            "--workspace",
            "proj",
        ],
    );
    wait_code(c, &["read", "guest", "timezone"], 102);
    ok(c, &["read", "b", "timezone"]);
    ok(c, &["info", "guest"]);
    let refreshed = cached();
    assert_eq!(refreshed["restricted"], true);
    for k in ["node_name", "node_id", "posix"] {
        assert!(refreshed[k].is_null());
    }
    ok(s, &["token", "remove", "guest"]);
    wait_code(c, &["info", "guest"], 101);
}

#[cfg(target_os = "linux")]
fn pair_project(env: &Env, mode: &str) {
    let token = json_of(&run(
        &env.server_home,
        &[
            "token",
            "add",
            "worker",
            mode,
            "--workspace",
            "proj",
            "--json",
        ],
    ));
    let pair = run(
        &env.client_home,
        &[
            "peer",
            "add",
            "worker",
            &env.listen,
            "--token",
            token["token"].as_str().unwrap(),
            "--fingerprint",
            &env.fp,
        ],
    );
    assert!(pair.status.success(), "{}", text(&pair));
}

/// Restricting a caller bars relaying unless the owner allows it. Later edits
/// keep the owner's choice.
#[test]
fn restricted_tokens_bar_relay_by_default() {
    let env = setup();
    let s = &env.server_home;
    let token = |args: &[&str]| {
        let mut cmd = vec!["token"];
        cmd.extend_from_slice(args);
        cmd.push("--json");
        let o = run(s, &cmd);
        assert!(o.status.success(), "{args:?}: {}", text(&o));
        json_of(&o)
    };
    assert_eq!(token(&["add", "a", "--restricted"])["no_relay"], true);
    assert_eq!(
        token(&["add", "b", "--preset", "strict", "--allow-relay"])["no_relay"],
        false
    );
    assert_eq!(
        token(&["set", "b", "--preset", "developer"])["no_relay"],
        false
    );
    assert_eq!(token(&["rotate", "b"])["no_relay"], false);
    token(&["add", "c"]);
    assert_eq!(token(&["set", "c", "--unrestricted"])["no_relay"], false);
    assert_eq!(token(&["set", "c", "--restricted"])["no_relay"], true);
    assert_eq!(token(&["set", "c", "--unrestricted"])["no_relay"], true);
    assert_eq!(
        token(&["set", "c", "--restricted", "--allow-relay"])["no_relay"],
        false
    );
    let both = ["token", "add", "d", "--no-relay", "--allow-relay"];
    assert!(!run(s, &both).status.success());

    let issued = token(&["rotate", "a"]);
    let c = &env.client_home;
    let paired = run(
        c,
        &[
            "peer",
            "add",
            "a",
            &env.listen,
            "--token",
            issued["token"].as_str().unwrap(),
            "--fingerprint",
            &env.fp,
        ],
    );
    assert!(paired.status.success(), "{}", text(&paired));
    let info = json_of(&run(c, &["info", "a", "--json"]));
    assert_eq!(info["caller_no_relay"], true);
    let marker = if cfg!(windows) {
        "echo \"relay=$env:AGENT_CLI_X_NO_RELAY\""
    } else {
        "echo \"relay=$AGENT_CLI_X_NO_RELAY\""
    };
    let o = run(c, &["exec", "a", marker]);
    assert!(text(&o).contains("relay=restricted"), "{}", text(&o));
}

/// Running work continues through wider access and a bad token file, and ends
/// when its own access is withdrawn.
#[cfg(unix)]
#[test]
fn running_jobs_follow_narrowed_access_only() {
    let env = setup();
    let (s, c) = (&env.server_home, &env.client_home);
    let ok = |home: &Path, args: &[&str]| {
        let o = run(home, args);
        assert!(o.status.success(), "{args:?}: {}", text(&o));
        o
    };
    let issued = json_of(&ok(
        s,
        &["token", "add", "worker", "--restricted", "--json"],
    ));
    ok(
        c,
        &[
            "peer",
            "add",
            "worker",
            &env.listen,
            "--token",
            issued["token"].as_str().unwrap(),
            "--fingerprint",
            &env.fp,
        ],
    );
    let start = || {
        let job = json_of(&ok(
            c,
            &["exec", "worker", "--detach", "--json", "sleep 60"],
        ));
        job["job_id"].as_str().unwrap().to_owned()
    };
    let status = |id: &str| {
        let jobs = json_of(&ok(c, &["job", "list", "b", "--json"]));
        let found = jobs["jobs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|j| j["id"] == id)
            .cloned();
        found.unwrap()["status"].as_str().unwrap().to_owned()
    };
    // The runner rechecks every 500 ms.
    let settle = || std::thread::sleep(Duration::from_millis(1500));
    let id = start();
    ok(s, &["token", "set", "worker", "--allow-relay"]);
    settle();
    assert_eq!(status(&id), "running");
    let path = s.join("tokens.toml");
    let good = fs::read(&path).unwrap();
    fs::write(&path, "broken = [").unwrap();
    settle();
    assert_eq!(status(&id), "running");
    let during = start();
    ok(c, &["exec", "worker", "echo still-allowed"]);
    settle();
    assert_eq!(status(&during), "running");
    fs::write(&path, good).unwrap();

    let policy = |args: &[&str]| {
        let mut cmd = vec!["policy"];
        cmd.extend_from_slice(args);
        cmd.extend_from_slice(&["--reason", "ticket"]);
        run(s, &cmd)
    };
    let before = fs::read(&path).unwrap();
    let refused = policy(&["lock", "worker", "write"]);
    assert!(!refused.status.success());
    assert!(text(&refused).contains("lock exec first"));
    assert_eq!(fs::read(&path).unwrap(), before);
    assert_eq!(status(&id), "running");
    assert!(policy(&["lock", "worker", "exec"]).status.success());
    settle();
    assert_eq!(status(&id), "killed");
    assert_eq!(status(&during), "killed");
    assert!(policy(&["lock", "worker", "write"]).status.success());
    let refused = policy(&["grant", "worker", "exec", "--ttl", "5m"]);
    assert!(text(&refused).contains("grant write first"));
    assert!(policy(&["grant", "worker", "write", "--ttl", "10m"])
        .status
        .success());
    assert!(policy(&["grant", "worker", "exec", "--ttl", "5m"])
        .status
        .success());
    assert!(!policy(&["revoke", "worker", "write"]).status.success());
}

#[cfg(target_os = "linux")]
fn check_project_jobs(env: &Env, cmd: &str) {
    let c = &env.client_home;
    let o = run(c, &["exec", "worker", "--cwd", "proj:src", cmd]);
    assert!(
        o.status.success() && text(&o).contains("workflow-ok"),
        "{}",
        text(&o)
    );
    let job = json_of(&run(
        c,
        &[
            "exec", "worker", "--detach", "--cwd", "proj:src", "--json", cmd,
        ],
    ));
    let logs = run(
        c,
        &[
            "job",
            "logs",
            "worker",
            job["job_id"].as_str().unwrap(),
            "--follow",
        ],
    );
    assert!(
        logs.status.success() && text(&logs).contains("workflow-ok"),
        "{}",
        text(&logs)
    );
}

#[cfg(target_os = "linux")]
#[test]
fn restricted_login_path_keeps_service_tools() {
    use std::os::unix::fs::PermissionsExt;
    let home = std::env::temp_dir().join(format!("acx-path-test-{}", std::process::id()));
    let tools = home.join("service-tools");
    fs::create_dir_all(&tools).unwrap();
    let tool = tools.join("acx-test-tool");
    fs::write(&tool, "#!/bin/sh\necho workflow-ok\n").unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        home.join(".bash_profile"),
        "export PATH=/usr/bin:/bin\nexport ACX_CAPTURE_READY=yes\n",
    )
    .unwrap();
    let path = format!("{}:/usr/bin:/bin", tools.display());
    let env = setup_full(
        false,
        &[],
        &[
            ("HOME", home.to_str().unwrap()),
            ("SHELL", "/bin/bash"),
            ("PATH", &path),
        ],
    );
    pair_project(&env, "--restricted");
    // Wait for the asynchronous login capture to replace the service PATH.
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let normal = run(
            &env.client_home,
            &[
                "exec",
                "b",
                r#"test "$ACX_CAPTURE_READY" = yes && ! command -v acx-test-tool"#,
            ],
        );
        if normal.status.success() {
            break;
        }
        assert!(Instant::now() < deadline, "login PATH never became active");
        std::thread::sleep(Duration::from_millis(100));
    }
    check_project_jobs(&env, "acx-test-tool");
    for shell in ["sh", "bash"] {
        let o = run(
            &env.client_home,
            &["exec", "worker", "--shell", shell, "acx-test-tool"],
        );
        assert!(
            o.status.success() && text(&o).contains("workflow-ok"),
            "{}",
            text(&o)
        );
    }
    let o = run(
        &env.client_home,
        &[
            "exec",
            "worker",
            "--env",
            "PATH=/usr/bin:/bin",
            "! command -v acx-test-tool",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    drop(env);
    fs::remove_dir_all(home).unwrap();
}

#[cfg(target_os = "linux")]
#[test]
fn restricted_linux_development_environment() {
    use std::os::unix::fs::PermissionsExt;
    let env = setup_instance(
        false,
        &[],
        &[
            ("TZ", "Pacific/Honolulu"),
            ("TEST_SERVICE_SECRET", "canary"),
        ],
        true,
    );
    let (s, c) = (&env.server_home, &env.client_home);
    let missing = run(
        s,
        &["token", "add", "bad", "--sandbox", "--workspace", "proj"],
    );
    assert_eq!(missing.status.code(), Some(102), "{}", text(&missing));
    assert!(!text(&run(s, &["token", "list"])).contains("bad"));
    pair_project(&env, "--restricted");
    let info = json_of(&run(c, &["info", "worker", "--json"]));
    assert_eq!(info["preset"], "developer");
    assert_eq!(info["read_project_env"], true);
    fs::write(
        env.ws.join("src/update_env.py"),
        r#"import os, sys, time
assert sys.argv[1:] == ['submit','prod','--wait']
assert os.getenv('TZ') == 'Pacific/Honolulu' and os.getenv('HOME') and os.getenv('PATH')
assert time.strftime('%z', time.localtime(1704067200)) == '-1000'
assert not any(os.getenv(k) for k in ['AGENT_CLI_X_HOME','TEST_SERVICE_SECRET','HTTPS_PROXY'])
print('workflow-ok')"#,
    )
    .unwrap();
    check_project_jobs(&env, "python3 update_env.py submit prod --wait");
    let web = env.ws.join("src/web");
    fs::create_dir_all(&web).unwrap();
    fs::write(web.join(".env"), "canary").unwrap();
    fs::write(web.join("index.html"), "ok").unwrap();
    let read = run(c, &["read", "worker", "proj:src/web/.env"]);
    assert!(
        read.status.success() && text(&read).contains("canary"),
        "{}",
        text(&read)
    );
    for shell in ["sh", "bash"] {
        for (cwd, cmd) in [
            ("proj:src", "cat web/.env"),
            ("proj:src/web", "cat .env"),
            ("proj:src/web", "cat -- './.env'"),
        ] {
            let out = run(c, &["exec", "worker", "--cwd", cwd, "--shell", shell, cmd]);
            assert!(out.status.success(), "{}", text(&out));
            assert_eq!(out.stdout, b"canary");
        }
    }
    for args in [
        &["exec", "worker", "--detach", "cat src/web/.env"][..],
        &["write", "worker", "src/web/.env", "--content", "bad"],
        &["exec", "worker", "cat src/web/.env > copied"],
        &["exec", "worker", "cat src/web/.env; printenv"],
        &["exec", "worker", "cat src/web/.env.prod"],
        &["exec", "worker", "cat ../.env"],
        &["exec", "worker", "cat /root/.env"],
        &["exec", "worker", "cat /proc/self/environ"],
        &["exec", "worker", "cat secrets/.env"],
    ] {
        let out = run(c, args);
        assert_eq!(out.status.code(), Some(102), "{args:?}: {}", text(&out));
    }
    assert!(!env.ws.join("copied").exists());
    check_project_jobs(
        &env,
        "tar --exclude=web/.env -cf bundle.tar web && echo workflow-ok",
    );
    let archive = fs::File::open(env.ws.join("src/bundle.tar")).unwrap();
    let files: Vec<_> = tar::Archive::new(archive)
        .entries()
        .unwrap()
        .map(|e| e.unwrap().path().unwrap().into_owned())
        .collect();
    assert!(files.iter().any(|p| p.ends_with("index.html")));
    assert!(!files.iter().any(|p| p.ends_with(".env")));
    let stub = env.ws.join("src/sshctl");
    fs::write(&stub, "#!/bin/sh\ntest \"$4\" = 'date; hostname; docker logs --timestamps web' && echo workflow-ok\n").unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    check_project_jobs(
        &env,
        r#"sshctl=./sshctl; "$sshctl" exec target -- 'date; hostname; docker logs --timestamps web'"#,
    );
    for name in ["TZ", "TZDIR"] {
        let denied = run(
            c,
            &[
                "exec",
                "worker",
                "--env",
                &format!("{name}=foo"),
                "echo test",
            ],
        );
        assert_eq!(denied.status.code(), Some(102), "{}", text(&denied));
    }
    let normal = run(
        c,
        &[
            "exec",
            "b",
            r#"test "$TEST_SERVICE_SECRET" = canary && test "$TZ" = Pacific/Honolulu"#,
        ],
    );
    assert!(normal.status.success(), "{}", text(&normal));

    // Explicit presets override the workspace default. Reapplying that
    // default is a separate owner action, even after config edits.
    let read = ["read", "worker", "src/web/.env"];
    let job = json_of(&run(
        c,
        &["exec", "worker", "--detach", "--json", "echo ok"],
    ));
    let id = job["job_id"].as_str().unwrap();
    assert!(run(c, &["job", "logs", "worker", id, "--follow"])
        .status
        .success());
    let set = |args: &[&str]| {
        let mut cmd = vec!["token", "set", "worker", "--json"];
        cmd.extend_from_slice(args);
        let out = run(s, &cmd);
        assert!(out.status.success(), "{}", text(&out));
        json_of(&out)["restricted"].clone()
    };
    assert_eq!(set(&["--preset", "strict"])["read_project_env"], false);
    assert_eq!(wait_code(c, &read, 102).status.code(), Some(102));
    for args in [
        &["exec", "worker", "cat src/web/.env"][..],
        &["job", "logs", "worker", id],
    ] {
        assert_eq!(run(c, args).status.code(), Some(102));
    }
    assert_eq!(set(&["--preset", "developer"])["read_project_env"], true);
    assert!(wait_code(c, &read, 0).status.success());
    let path = s.join("config.toml");
    let edited = fs::read_to_string(&path)
        .unwrap()
        .replace("read_project_env = true", "read_project_env = false")
        .replace("upload = true", "upload = false");
    fs::write(path, edited).unwrap();
    assert_eq!(set(&["--no-relay"])["read_project_env"], true);
    let profile = set(&["--restricted"]);
    assert_eq!(profile["preset"], "developer");
    assert_eq!(profile["read_project_env"], false);
    assert_eq!(profile["upload"], false);
    assert_eq!(wait_code(c, &read, 102).status.code(), Some(102));
    let rotated = json_of(&run(s, &["token", "rotate", "worker", "--json"]));
    assert_eq!(rotated["restricted"], profile);
}

#[cfg(target_os = "linux")]
#[test]
fn developer_cleanup_only_trashes_the_approved_tree() {
    let env = setup_options(
        false,
        &[
            (
                "[policy]",
                "[policy]\ndeveloper_cleanup_dirs = ['proj:build/venv']",
            ),
            (
                "deny_paths = [",
                "deny_paths = [\n  'proj:build/venv/owner.key',",
            ),
        ],
    );
    let (s, c) = (&env.server_home, &env.client_home);
    pair_project(&env, "--restricted");
    let root = env.ws.join("build/venv");
    for name in ["babel/localtime", "tzdata/zoneinfo"] {
        fs::create_dir_all(root.join(name)).unwrap();
    }
    for file in [
        "babel/localtime/data",
        "tzdata/zoneinfo/UTC",
        "bundle.pem",
        "test.key",
    ] {
        fs::write(root.join(file), "fixture").unwrap();
    }
    let denied = |args: &[&str]| {
        let out = run(c, args);
        assert_eq!(out.status.code(), Some(102), "{args:?} {}", text(&out));
        assert!(root.join("bundle.pem").exists());
    };
    let remove = ["rm", "worker", "-r", "proj:build/venv"];
    denied(&remove);
    let set = run(
        s,
        &[
            "token",
            "set",
            "worker",
            "--preset",
            "developer",
            "--workspace",
            "proj",
        ],
    );
    assert!(set.status.success(), "{}", text(&set));
    denied(&["read", "worker", "build/venv/bundle.pem"]);
    denied(&["read", "worker", "build/venv/babel/localtime/data"]);
    denied(&["rm", "worker", "build/venv/test.key"]);
    denied(&["rm", "worker", "-r", "build/venv/babel"]);
    denied(&["rm", "worker", "-r", "build"]);
    denied(&["rm", "worker", "-r", "build/venv", "--permanent"]);
    for file in [".env", "owner.key"] {
        fs::write(root.join(file), "protected").unwrap();
        denied(&remove);
        fs::remove_file(root.join(file)).unwrap();
    }
    let out = run(c, &["rm", "worker", "-r", "build/venv", "--json"]);
    assert!(out.status.success(), "{}", text(&out));
    let result = json_of(&out);
    assert_eq!(result["method"], "trash");
    assert_eq!(result["can_rollback"], false);
    assert!(!root.exists());
    let restore = run(c, &["rollback", "b", result["op_id"].as_str().unwrap()]);
    assert!(restore.status.success(), "{}", text(&restore));
    assert_eq!(fs::read(root.join("test.key")).unwrap(), b"fixture");
}

#[cfg(target_os = "linux")]
#[test]
fn restricted_site_profile_cannot_override_owner_deny() {
    let env = setup_options(false, &[("[policy]", "[policy.profiles.site]\nworkspace = 'proj'\npreset = 'developer'\ndefault = true\n[policy]")]);
    pair_project(&env, "--restricted");
    let (s, c) = (&env.server_home, &env.client_home);
    let info = json_of(&run(c, &["info", "worker", "--json"]));
    assert_eq!(info["preset"], "developer");
    assert_eq!(info["read_project_env"], true);
    assert_eq!(run(c, &["read", "worker", ".env"]).status.code(), Some(102));
    assert_eq!(
        run(c, &["exec", "worker", "cat .env"]).status.code(),
        Some(102)
    );
    for args in [
        &["--preset", "sandbox"][..],
        &["--preset", "developer", "--profile", "site"],
        &["--preset", "strict", "--unrestricted"],
        &["--preset", "unknown"],
    ] {
        let mut cmd = vec!["token", "set", "worker"];
        cmd.extend_from_slice(args);
        assert!(!run(s, &cmd).status.success());
    }
    let info = json_of(&run(c, &["info", "worker", "--json"]));
    assert_eq!(info["preset"], "developer");
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires Linux root, /usr/bin/bwrap, user namespaces and a traversable temporary parent"]
fn linux_sandbox_project() {
    use std::os::unix::fs::PermissionsExt;
    let env = setup_full(false, &[("[policy]", "[policy.sandboxes.proj]\nuid = 61004\ngid = 61004\nnetwork = 'none'\ncpu_seconds = 20\naddress_space_mb = 512\n[policy]")], &[("TEST_SERVICE_SECRET","canary"), ("TZ","America/Los_Angeles"), ("TZDIR","/usr/share/zoneinfo")]);
    let (s, c) = (&env.server_home, &env.client_home);
    fs::set_permissions(env.ws.parent().unwrap(), fs::Permissions::from_mode(0o711)).unwrap();
    std::os::unix::fs::chown(env.ws.join("src"), Some(61004), Some(61004)).unwrap();
    pair_project(&env, "--sandbox");
    let info = json_of(&run(c, &["info", "worker", "--json"]));
    assert_eq!(info["sandbox"], true);
    assert_eq!(info["preset"], "sandbox");
    assert_eq!(info["read_project_env"], false);
    let changed = json_of(&run(
        s,
        &["token", "set", "worker", "--preset", "sandbox", "--json"],
    ));
    assert_eq!(changed["restricted"]["sandbox"], true);
    assert_eq!(info["sandbox_network"], "none");
    assert!(fs::read_to_string(s.join("tokens.toml"))
        .unwrap()
        .contains("sandbox:"));
    fs::write(
        env.ws.join("src/check.py"),
        format!(
            r#"import os, resource, pathlib, time
P = pathlib.Path
assert os.getcwd() == '/work/src'
assert os.getuid() == os.getgid() == 61004 and not os.getgroups()
assert not os.getenv('AGENT_CLI_X_HOME') and not os.getenv('TEST_SERVICE_SECRET')
assert os.getenv('TZ') == 'America/Los_Angeles'
assert os.getenv('TZDIR') == '/usr/share/zoneinfo'
assert [time.strftime('%z', time.localtime(t)) for t in (1704067200, 1719792000)] == ['-0800', '-0700']
assert resource.getrlimit(resource.RLIMIT_CPU)[1] == 20
assert resource.getrlimit(resource.RLIMIT_AS)[1] == 512 * 1024**2
assert not P('/root').exists() and not os.access('/etc/localtime', os.W_OK)
assert not P({:?}).exists()
assert 'NoNewPrivs:\t1' in P('/proc/self/status').read_text()
assert 'CapEff:\t0000000000000000' in P('/proc/self/status').read_text()
assert not os.access('/', os.W_OK) and not os.access('/usr', os.W_OK)
assert all('lo:' in line for line in P('/proc/net/dev').read_text().splitlines()[2:])
for f in [P.home()/'private', P('/tmp/private')]:
    assert not f.exists()
    f.write_text('temporary')
P('built.txt').write_text('ok')
print('workflow-ok')"#,
            s.join("config.toml")
        ),
    )
    .unwrap();
    check_project_jobs(&env, "python3 check.py");
    assert_eq!(
        fs::read_to_string(env.ws.join("src/built.txt")).unwrap(),
        "ok"
    );
    for args in [["--env", "LD_PRELOAD=invalid"], ["--shell", "pwsh"]] {
        let o = run(c, &["exec", "worker", args[0], args[1], "echo no"]);
        assert_eq!(o.status.code(), Some(102), "{}", text(&o));
    }
    let o = run(
        c,
        &[
            "exec",
            "worker",
            "--shell",
            "bash",
            "--stdin",
            env.ws.join("src/main.rs").to_str().unwrap(),
            "cat",
        ],
    );
    assert!(
        o.status.success() && text(&o).contains("fn main"),
        "{}",
        text(&o)
    );
    let o = run(
        s,
        &[
            "token",
            "set",
            "worker",
            "--restricted",
            "--workspace",
            "proj",
        ],
    );
    assert!(o.status.success(), "{}", text(&o));
    let o = run(
        s,
        &["token", "set", "worker", "--sandbox", "--workspace", "proj"],
    );
    assert!(o.status.success(), "{}", text(&o));
    let o = run(
        c,
        &["exec", "worker", "--cwd", "proj:src", "python3 check.py"],
    );
    assert!(o.status.success(), "{}", text(&o));
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires Linux root, /usr/bin/bwrap, user namespaces and a traversable temporary parent"]
fn linux_sandbox_inherit_and_failed_launch() {
    use std::os::unix::fs::PermissionsExt;
    let env = setup_options(
        false,
        &[(
            "[policy]",
            "[policy.sandboxes.proj]\nuid = 61005\ngid = 61005\nnetwork = 'inherit'\n[policy]",
        )],
    );
    fs::set_permissions(env.ws.parent().unwrap(), fs::Permissions::from_mode(0o711)).unwrap();
    pair_project(&env, "--sandbox");
    let c = &env.client_home;
    if std::env::var_os("TZ").is_none() {
        // Compare fixed instants with the service's system time zone, without
        // assuming the test machine uses a particular zone or observes DST.
        let reference = Command::new("python3")
            .args(["-c", "import time; print([time.strftime('%z', time.localtime(t)) for t in (1704067200, 1719792000)])"])
            .output().unwrap();
        assert!(reference.status.success());
        let offsets = String::from_utf8(reference.stdout).unwrap();
        fs::write(
            env.ws.join("src/clock.py"),
            format!(
                r#"import os, time
assert 'TZ' not in os.environ
assert os.path.isfile('/etc/localtime') == {}
assert [time.strftime('%z', time.localtime(t)) for t in (1704067200, 1719792000)] == {}
print('workflow-ok')"#,
                if Path::new("/etc/localtime").is_file() {
                    "True"
                } else {
                    "False"
                },
                offsets.trim()
            ),
        )
        .unwrap();
        check_project_jobs(&env, "python3 clock.py");
    }
    let net = fs::read_link("/proc/self/ns/net").unwrap();
    let o = run(c, &["exec", "worker", "readlink /proc/self/ns/net"]);
    assert!(o.status.success(), "{}", text(&o));
    assert_eq!(
        String::from_utf8_lossy(&o.stdout).trim(),
        net.to_str().unwrap()
    );
    // Block the configured worker's access to the workspace. The service UID
    // would be able to create this marker if it fell back to direct execution.
    fs::set_permissions(env.ws.parent().unwrap(), fs::Permissions::from_mode(0o700)).unwrap();
    let cmd = "touch unexpected-fallback";
    let o = run(c, &["exec", "worker", cmd]);
    assert!(!o.status.success(), "{}", text(&o));
    let job = run(c, &["exec", "worker", "--detach", "--json", cmd]);
    if job.status.success() {
        let job = json_of(&job);
        let logs = run(
            c,
            &[
                "job",
                "logs",
                "worker",
                job["job_id"].as_str().unwrap(),
                "--follow",
            ],
        );
        assert!(!logs.status.success(), "{}", text(&logs));
    }
    assert!(!env.ws.join("unexpected-fallback").exists());
}

#[cfg(target_os = "linux")]
#[test]
#[ignore = "requires Linux root and bubblewrap"]
fn sandbox_owner_actions() {
    let env=setup_options(false,&[("[policy]","[policy.sandboxes.proj]\nuid=61004\ngid=61004\nnetwork='inherit'\n[policy]\nrequire_sandbox=true")]);
    let (s, c) = (&env.server_home, &env.client_home);
    pair_project(&env, "--sandbox");
    let dir = s.join("actions");
    fs::create_dir(&dir).unwrap();
    let f = dir.join("plan.toml");
    let spec = "program='/usr/bin/echo'\nargs=['approved']\nuid=61007\ngid=61007\n";
    fs::write(&f, spec).unwrap();
    let invoke = || run(c, &["policy", "run", "worker", "plan"]);
    let grant = || {
        run(
            s,
            &[
                "policy",
                "approve",
                "worker",
                "plan",
                "--ttl",
                "1m",
                "--reason",
                "test case",
            ],
        )
    };
    assert_eq!(invoke().status.code(), Some(102));
    assert_eq!(
        run(s, &["token", "set", "worker", "--unrestricted"])
            .status
            .code(),
        Some(102)
    );
    let approval = grant();
    assert!(approval.status.success(), "{}", text(&approval));
    assert_eq!(String::from_utf8_lossy(&invoke().stdout).trim(), "approved");
    fs::write(&f, spec.replace("approved", "changed")).unwrap();
    assert_eq!(invoke().status.code(), Some(102));
    fs::write(&f, spec.replace("61007", "61004")).unwrap();
    assert_eq!(grant().status.code(), Some(102));
    fs::write(&f, spec).unwrap();
    assert!(run(
        s,
        &[
            "policy",
            "withdraw",
            "worker",
            "plan",
            "--reason",
            "test complete"
        ]
    )
    .status
    .success());
    assert_eq!(invoke().status.code(), Some(102));
}
