//! exec 的运行环境：登录环境（Linux）、注册表里新增的 PATH（Windows）、POSIX 工具（Windows）。
//!
//! 结果以“要额外设置的环境变量”给出，放在用户 `--env` 之前；前台命令、预热 shell 与后台任务共用。

use crate::config::Policy;
use crate::toolchain::{self, Posix, PosixMode};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// 工具清单的缓存时间：新装的工具在这之后出现在 info 里。
const TOOLS_TTL: Duration = Duration::from_secs(60);

/// 登录 shell 输出环境变量的最长等待时间（`.bashrc` 里卡住的命令不能拖住 serve）。
#[cfg(unix)]
const LOGIN_TIMEOUT: Duration = Duration::from_secs(10);

/// 登录环境里不传给命令的变量：随 shell 会话变化的，以及 exec 自己设置的（见 `exec::apply_base_env`）。
#[cfg(any(unix, test))]
const SKIP_VARS: &[&str] = &[
    "_",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "TERM",
    "PS1",
    "PS2",
    "PS4",
    "PROMPT_COMMAND",
    "COLUMNS",
    "LINES",
    "HISTFILE",
    "CI",
    "NO_COLOR",
    "GIT_TERMINAL_PROMPT",
    "GIT_PAGER",
    "PAGER",
    "TMUX",
    "TMUX_PANE",
    "SSH_TTY",
];

pub struct ExecEnv {
    login: bool,
    mode: PosixMode,
    posix: Option<Posix>,
    posix_error: Option<String>,
    prelude: String,
    /// Linux 登录环境中与 serve 自身不同的变量；采集完成前为空。
    login_vars: OnceLock<std::result::Result<BTreeMap<String, String>, String>>,
    tools: Mutex<Option<(Instant, Vec<&'static str>)>>,
}

impl ExecEnv {
    /// 探测 POSIX 工具（多调用程序首次需要建链接目录），Linux 在后台线程采集登录环境。
    pub fn new(policy: &Policy, home: &Path) -> std::sync::Arc<Self> {
        let mode = policy.posix_tools;
        let (posix, posix_error) = if mode == PosixMode::Off {
            (None, None)
        } else {
            let custom = policy.posix_dir.as_deref().map(Path::new);
            let path = std::env::var_os("PATH").unwrap_or_default();
            let path = windows_fresh_path(&path, policy.login_env).unwrap_or(path);
            match toolchain::detect_posix(custom, &path, home) {
                Ok(p) => (p, None),
                Err(e) => (None, Some(e)),
            }
        };
        let prelude = posix
            .as_ref()
            .map(|p| toolchain::ps_prelude(p, mode))
            .unwrap_or_default();
        let env = std::sync::Arc::new(Self {
            login: policy.login_env,
            mode,
            posix,
            posix_error,
            prelude,
            login_vars: OnceLock::new(),
            tools: Mutex::new(None),
        });
        #[cfg(unix)]
        if env.login {
            let e = std::sync::Arc::clone(&env);
            std::thread::spawn(move || {
                let r = capture_login_env();
                if let Err(msg) = &r {
                    crate::slog!("  login env: {msg}; exec uses serve's own environment (policy.login_env = false silences this)");
                }
                let _ = e.login_vars.set(r);
            });
        }
        #[cfg(not(unix))]
        let _ = env.login_vars.set(Ok(BTreeMap::new()));
        env
    }

    /// 启动日志里的一行说明（没有探测到工具时为 None）。
    pub fn describe(&self) -> Option<String> {
        if let Some(e) = &self.posix_error {
            return Some(format!("posix tools: {e}"));
        }
        let p = self.posix.as_ref()?;
        Some(format!(
            "posix tools: {} ({}, mode {})",
            p.kind,
            p.dir.display(),
            mode_name(self.mode)
        ))
    }

    /// PowerShell 命令前的准备语句（`full` 模式下的别名）。
    pub fn prelude(&self) -> &str {
        &self.prelude
    }

    /// 每条命令额外设置的环境变量（在用户 `--env` 之前应用）。
    pub fn vars(&self) -> BTreeMap<String, String> {
        let mut vars = match self.login_vars.get() {
            Some(Ok(v)) => v.clone(),
            _ => BTreeMap::new(),
        };
        if cfg!(windows) {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let mut fresh = windows_fresh_path(&path, self.login).unwrap_or_else(|| path.clone());
            if let Some(p) = &self.posix {
                fresh = append_path(&fresh, &p.dir);
            }
            if fresh != path {
                vars.insert("PATH".into(), fresh.to_string_lossy().into_owned());
            }
        }
        vars
    }

    /// 命令实际看到的 PATH。
    fn effective_path(&self) -> OsString {
        self.vars()
            .remove("PATH")
            .map(OsString::from)
            .or_else(|| std::env::var_os("PATH"))
            .unwrap_or_default()
    }

    /// info 字段：常用工具、POSIX 工具与 Windows 上的 bash。
    pub fn info(&self) -> Value {
        let tools = {
            let mut cache = self.tools.lock().unwrap_or_else(|e| e.into_inner());
            match cache.as_ref() {
                Some((at, t)) if at.elapsed() < TOOLS_TTL => t.clone(),
                _ => {
                    let t = toolchain::dev_tools(&self.effective_path());
                    *cache = Some((Instant::now(), t.clone()));
                    t
                }
            }
        };
        let mut v = json!({
            "tools": tools,
            // 不适用或未启用时为 null：旧缓存据此清除
            "posix": self.posix.as_ref().map(|p| json!({
                "kind": p.kind,
                "mode": mode_name(self.mode),
                "dir": p.dir.to_string_lossy(),
            })),
        });
        if cfg!(windows) {
            v["bash"] = json!(toolchain::windows_bash(false).map(|(_, kind)| kind));
        }
        if let Some(e) = &self.posix_error {
            v["posix_error"] = json!(e);
        }
        if let Some(Err(e)) = self.login_vars.get() {
            v["login_env_error"] = json!(e);
        }
        v
    }
}

fn mode_name(m: PosixMode) -> &'static str {
    match m {
        PosixMode::Off => "off",
        PosixMode::Path => "path",
        PosixMode::Full => "full",
    }
}

// Ordinary restricted Linux jobs share the login shell's tool order, but
// /etc/profile can replace PATH and hide tools installed by the service owner.
// Never add the working directory through an empty or relative component.
pub(super) fn restricted_path(login: Option<&str>, service: Option<&str>) -> Option<String> {
    let mut seen = std::collections::HashSet::new();
    let mut dirs = Vec::new();
    for source in [login, service].into_iter().flatten() {
        for dir in std::env::split_paths(source) {
            if dir.is_absolute()
                && !dir
                    .components()
                    .any(|c| c == std::path::Component::ParentDir)
                && seen.insert(dir.clone())
            {
                dirs.push(dir);
            }
        }
    }
    if dirs.is_empty() {
        return None;
    }
    std::env::join_paths(dirs).ok()?.into_string().ok()
}

fn path_key(p: &Path) -> String {
    let s = p.to_string_lossy();
    let s = s.trim_end_matches(['\\', '/']);
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_string()
    }
}

/// 把目录追加到 PATH 末尾（已存在则不变）。
fn append_path(path: &OsString, dirs: &Path) -> OsString {
    append_all(path, std::iter::once(dirs.to_path_buf()))
}

fn append_all(path: &OsString, extra: impl Iterator<Item = std::path::PathBuf>) -> OsString {
    let mut list: Vec<std::path::PathBuf> = std::env::split_paths(path).collect();
    let mut seen: std::collections::HashSet<String> = list.iter().map(|p| path_key(p)).collect();
    let before = list.len();
    for d in extra {
        if !d.as_os_str().is_empty() && seen.insert(path_key(&d)) {
            list.push(d);
        }
    }
    if list.len() == before {
        return path.clone();
    }
    std::env::join_paths(list).unwrap_or_else(|_| path.clone())
}

/// Windows：serve 启动后才写进注册表的 PATH 目录（新装的工具）追加到末尾；原有顺序不变。
fn windows_fresh_path(path: &OsString, enabled: bool) -> Option<OsString> {
    if !enabled {
        return None;
    }
    #[cfg(windows)]
    {
        let reg = registry_path();
        if reg.is_empty() {
            return None;
        }
        Some(append_all(
            path,
            reg.into_iter().map(std::path::PathBuf::from),
        ))
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// 注册表里的系统 PATH 与用户 PATH（展开 %VAR%）。
#[cfg(windows)]
fn registry_path() -> Vec<String> {
    use windows_sys::Win32::System::Registry::{
        RegGetValueW, HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_NOEXPAND,
        RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ,
    };
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }
    fn read(root: HKEY, key: &str) -> Option<String> {
        let (k, v) = (wide(key), wide("Path"));
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ | RRF_NOEXPAND;
        let mut len = 0u32;
        // SAFETY: 只查询长度，指针均有效
        let rc = unsafe {
            RegGetValueW(
                root,
                k.as_ptr(),
                v.as_ptr(),
                flags,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut len,
            )
        };
        if rc != 0 || len == 0 {
            return None;
        }
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        // SAFETY: 缓冲区长度为 len 字节
        let rc = unsafe {
            RegGetValueW(
                root,
                k.as_ptr(),
                v.as_ptr(),
                flags,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut len,
            )
        };
        if rc != 0 {
            return None;
        }
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }
    [
        (
            HKEY_LOCAL_MACHINE,
            r"SYSTEM\CurrentControlSet\Control\Session Manager\Environment",
        ),
        (HKEY_CURRENT_USER, "Environment"),
    ]
    .into_iter()
    .filter_map(|(root, key)| read(root, key))
    .flat_map(|s| s.split(';').map(expand_vars).collect::<Vec<_>>())
    .filter(|s| !s.trim().is_empty())
    .collect()
}

/// 展开 `%NAME%`（Windows 环境变量不区分大小写，标准库的读取同样不区分）；未定义的保持原样。
#[cfg(any(windows, test))]
fn expand_vars(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => {
                let name = &after[..end];
                match std::env::var(name) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(name);
                        out.push('%');
                    }
                }
                rest = &after[end + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Linux：用登录 + 交互方式运行用户的 shell 输出环境变量（`-i` 才会执行 `~/.bashrc` 里 nvm 等段落）。
/// 新会话、无控制终端、stdin 为空，超时即杀掉整个会话。只返回与 serve 自身不同的变量。
#[cfg(unix)]
fn capture_login_env() -> std::result::Result<BTreeMap<String, String>, String> {
    use std::io::Read;
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    const MARK: &[u8] = b"\0__AGENT_CLI_X_ENV__\0";
    let shell = std::env::var("SHELL")
        .ok()
        .filter(|s| s.starts_with('/') && Path::new(s).is_file())
        .unwrap_or_else(|| "/bin/sh".into());
    let mut c = Command::new(&shell);
    c.args([
        "-l",
        "-i",
        "-c",
        r"printf '\000__AGENT_CLI_X_ENV__\000'; env -0",
    ])
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
    // SAFETY: setsid 在 fork 后、exec 前调用，只影响子进程
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        });
    }
    let mut child = c.spawn().map_err(|e| format!("cannot run {shell}: {e}"))?;
    let mut out = child.stdout.take().expect("piped");
    let reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.by_ref().take(4 << 20).read_to_end(&mut buf);
        buf
    });
    let deadline = Instant::now() + LOGIN_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                // SAFETY: 子进程是新会话的首进程，负 pid 结束整个进程组
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGKILL);
                }
                let _ = child.wait();
                return Err(format!(
                    "`{shell} -l -i` did not finish within {} s (check ~/.profile / ~/.bashrc)",
                    LOGIN_TIMEOUT.as_secs()
                ));
            }
        }
    }
    let buf = reader.join().unwrap_or_default();
    let start = buf
        .windows(MARK.len())
        .position(|w| w == MARK)
        .ok_or_else(|| format!("`{shell} -l -i` printed no environment"))?;
    Ok(diff_env(&buf[start + MARK.len()..], |k| {
        std::env::var(k).ok()
    }))
}

/// 解析 `env -0` 的输出，只保留与 `current` 不同、且不在 [`SKIP_VARS`] 里的变量。
#[cfg(any(unix, test))]
fn diff_env(raw: &[u8], current: impl Fn(&str) -> Option<String>) -> BTreeMap<String, String> {
    raw.split(|&b| b == 0)
        .filter_map(|item| {
            let s = std::str::from_utf8(item).ok()?;
            let (k, v) = s.split_once('=')?;
            let valid = !k.is_empty()
                && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && !SKIP_VARS.contains(&k)
                && !k.starts_with("AGENT_CLI_X")
                && !k.starts_with("BASH_FUNC_");
            (valid && current(k).as_deref() != Some(v)).then(|| (k.to_string(), v.to_string()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn restricted_path_preserves_login_order_without_cwd() {
        assert_eq!(
            restricted_path(
                Some("/profile/bin:/usr/bin::."),
                Some("/tools/bin:/usr/bin/:bin:/a/../b:/tools/bin")
            )
            .as_deref(),
            Some("/profile/bin:/usr/bin:/tools/bin")
        );
        assert_eq!(restricted_path(None, Some("/bin")).as_deref(), Some("/bin"));
        assert_eq!(restricted_path(Some("/bin"), None).as_deref(), Some("/bin"));
        assert_eq!(
            restricted_path(Some(""), Some("/bin")).as_deref(),
            Some("/bin")
        );
        assert_eq!(restricted_path(Some(".::bin"), None), None);
    }

    #[test]
    fn login_env_keeps_only_changed_useful_vars() {
        let raw = b"PATH=/home/u/.cargo/bin:/usr/bin\0HOME=/home/u\0PWD=/x\0SHLVL=2\0NVM_DIR=/home/u/.nvm\0CI=0\0AGENT_CLI_X_NO_RELAY=x\0BASH_FUNC_f%%=() {}\0bad\0";
        let cur = |k: &str| match k {
            "PATH" => Some("/usr/bin".to_string()),
            "HOME" => Some("/home/u".to_string()),
            _ => None,
        };
        let got = diff_env(raw, cur);
        let keys: Vec<&str> = got.keys().map(String::as_str).collect();
        assert_eq!(keys, vec!["NVM_DIR", "PATH"]);
        assert_eq!(got["PATH"], "/home/u/.cargo/bin:/usr/bin");
    }

    #[test]
    fn append_keeps_order_and_skips_known_dirs() {
        let sep = if cfg!(windows) { ";" } else { ":" };
        let path = OsString::from(format!("/a{sep}/b/"));
        let got = append_all(
            &path,
            ["/b", "/c", "", "/a"]
                .into_iter()
                .map(std::path::PathBuf::from),
        );
        assert_eq!(got, OsString::from(format!("/a{sep}/b/{sep}/c")));
        assert_eq!(append_all(&path, std::iter::empty()), path);
    }

    #[test]
    fn expands_percent_vars() {
        std::env::set_var("ACX_TEST_EXPAND", "X");
        assert_eq!(expand_vars("%ACX_TEST_EXPAND%\\bin"), "X\\bin");
        assert_eq!(
            expand_vars("%ACX_UNDEFINED_Q%\\a%"),
            "%ACX_UNDEFINED_Q%\\a%"
        );
        assert_eq!(expand_vars("100%"), "100%");
    }
}
