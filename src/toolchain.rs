//! 开发工具探测：`info` 里的工具清单，Windows 上的 POSIX 命令（WinuxCmd / uutils coreutils /
//! busybox / Git for Windows / MSYS2）与 bash。
//!
//! 只按 PATH 和固定安装位置查找文件，不运行被探测的程序（多调用程序列出子命令时除外，且只在首次）。

use serde::Deserialize;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// `info` 报告的常用开发工具。同一组里只报告第一个找到的名字（python3 / python）。
const DEV_TOOLS: &[&[&str]] = &[
    &["git"],
    &["rg"],
    &["python3", "python"],
    &["node"],
    &["pnpm"],
    &["yarn"],
    &["uv"],
    &["cargo"],
    &["go"],
    &["java"],
    &["dotnet"],
    &["gcc"],
    &["clang"],
    &["cmake"],
    &["make"],
    &["docker"],
    &["kubectl"],
    // 能接收委派任务的 AI 编程 CLI
    &["codex"],
    &["claude"],
    &["gemini"],
];

/// Windows exec 中 POSIX 工具的用法（`policy.posix_tools`）。
#[derive(Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum PosixMode {
    /// 不改动 exec 的 PATH
    Off,
    /// 工具目录追加到 PATH 末尾：grep、sed、head 等可用，Windows 程序与 PowerShell 别名优先
    #[default]
    Path,
    /// 另外让 PowerShell 里的 ls、cat、rm、cp 等同名命令也指向这些工具
    Full,
}

/// `full` 模式下改指向 POSIX 程序的名字：PowerShell 别名（ls、cat、rm…）
/// 以及与 Windows 自带程序重名的命令（find、sort、timeout）。
pub const SHADOWED: &[&str] = &[
    "ls", "cat", "cp", "mv", "rm", "sort", "tee", "diff", "find", "timeout", "curl", "wget",
];

/// 在 `path` 列出的目录里找可执行文件。Windows 依次尝试 .exe/.cmd/.bat/.com，
/// 跳过长度为 0 的“应用执行别名”（WindowsApps 里的 python.exe 会打开应用商店）。
pub fn which_in(path: &OsStr, name: &str) -> Option<PathBuf> {
    let exts: &[&str] = if cfg!(windows) && Path::new(name).extension().is_none() {
        &[".exe", ".cmd", ".bat", ".com"]
    } else {
        &[""]
    };
    std::env::split_paths(path).find_map(|dir| {
        exts.iter()
            .map(|e| dir.join(format!("{name}{e}")))
            .find(|p| is_program(p))
    })
}

fn is_program(p: &Path) -> bool {
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// `path` 中能找到的常用开发工具。
pub fn dev_tools(path: &OsStr) -> Vec<&'static str> {
    DEV_TOOLS
        .iter()
        .filter_map(|group| group.iter().copied().find(|n| which_in(path, n).is_some()))
        .collect()
}

/// 探测到的 POSIX 工具集：`dir` 里是一个个独立的命令程序（ls.exe、grep.exe…）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Posix {
    /// winuxcmd / uutils / busybox / git / msys2 / custom
    pub kind: &'static str,
    pub dir: PathBuf,
}

impl Posix {
    /// 工具目录里的某个命令程序。
    pub fn program(&self, name: &str) -> Option<PathBuf> {
        let p = self
            .dir
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        is_program(&p).then_some(p)
    }
}

/// 目录里是否有独立的常用命令程序（而不只是一个多调用程序）。
fn has_programs(dir: &Path) -> bool {
    ["ls", "cat", "head"]
        .iter()
        .all(|n| is_program(&dir.join(format!("{n}{}", std::env::consts::EXE_SUFFIX))))
}

/// 查找 POSIX 工具集（仅 Windows 有意义）。`custom` 为 `policy.posix_dir`：
/// 可以是放着 ls.exe 等程序的目录，也可以是多调用程序本身（coreutils.exe / busybox.exe）。
/// 只有多调用程序时，在 `home/posix/<kind>` 里为它的每个子命令建硬链接（见 [`materialize`]）。
pub fn detect_posix(
    custom: Option<&Path>,
    path: &OsStr,
    home: &Path,
) -> Result<Option<Posix>, String> {
    if let Some(c) = custom {
        if c.is_dir() && has_programs(c) {
            return Ok(Some(Posix {
                kind: "custom",
                dir: c.to_path_buf(),
            }));
        }
        let exe = if c.is_file() {
            Some(c.to_path_buf())
        } else {
            ["coreutils", "busybox", "busybox64", "winuxcmd"]
                .iter()
                .map(|n| c.join(format!("{n}{}", std::env::consts::EXE_SUFFIX)))
                .find(|p| is_program(p))
        };
        let Some(exe) = exe else {
            return Err(format!(
                "policy.posix_dir {} has no ls/cat/head programs and no coreutils/busybox multi-call program",
                c.display()
            ));
        };
        return materialize("custom", &exe, home).map(Some);
    }
    if !cfg!(windows) {
        return Ok(None);
    }
    // 多调用程序：所在目录已有独立命令（安装器建好的链接 / scoop shim）就直接用
    for (kind, names) in [
        ("winuxcmd", &["winuxcmd"][..]),
        ("uutils", &["coreutils"][..]),
        ("busybox", &["busybox", "busybox64"][..]),
    ] {
        for n in names {
            if let Some(exe) = which_in(path, n) {
                let dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
                if has_programs(&dir) {
                    return Ok(Some(Posix { kind, dir }));
                }
                return materialize(kind, &exe, home).map(Some);
            }
        }
    }
    if let Some(root) = git_root(path) {
        let dir = root.join(r"usr\bin");
        if has_programs(&dir) {
            return Ok(Some(Posix { kind: "git", dir }));
        }
    }
    let msys = PathBuf::from(r"C:\msys64\usr\bin");
    if has_programs(&msys) {
        return Ok(Some(Posix {
            kind: "msys2",
            dir: msys,
        }));
    }
    Ok(None)
}

/// 为多调用程序建立“每个子命令一个程序”的目录：先把程序复制进来（保证与链接同一个卷），
/// 再为 `--list` 列出的每个子命令建硬链接；程序按文件名分派子命令。
/// 源程序大小和修改时间不变时直接复用上次的结果。
pub fn materialize(kind: &'static str, exe: &Path, home: &Path) -> Result<Posix, String> {
    let dir = home.join("posix").join(kind);
    let meta = std::fs::metadata(exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    let stamp = format!(
        "{}\n{}\n{:?}\n",
        exe.display(),
        meta.len(),
        meta.modified().ok()
    );
    let stamp_path = dir.join(".source");
    if std::fs::read_to_string(&stamp_path).ok().as_deref() == Some(stamp.as_str())
        && has_programs(&dir)
    {
        return Ok(Posix { kind, dir });
    }
    let applets = list_applets(exe)?;
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let suffix = std::env::consts::EXE_SUFFIX;
    let copy = dir.join(format!(".multicall{suffix}"));
    std::fs::copy(exe, &copy).map_err(|e| format!("copy {}: {e}", exe.display()))?;
    for a in &applets {
        let link = dir.join(format!("{a}{suffix}"));
        if std::fs::hard_link(&copy, &link).is_err() {
            std::fs::copy(&copy, &link).map_err(|e| format!("{}: {e}", link.display()))?;
        }
    }
    std::fs::write(&stamp_path, stamp).map_err(|e| format!("{}: {e}", stamp_path.display()))?;
    if !has_programs(&dir) {
        return Err(format!(
            "{} does not provide ls/cat/head; set policy.posix_dir to a directory of POSIX programs",
            exe.display()
        ));
    }
    Ok(Posix { kind, dir })
}

/// 多调用程序的子命令列表：先试 `--list`（uutils、busybox：每行一个名字），
/// 再试 `--list-all`（WinuxCmd：每行“名字 用法”，续行缩进更深）。
fn list_applets(exe: &Path) -> Result<Vec<String>, String> {
    for flag in ["--list", "--list-all"] {
        let mut c = std::process::Command::new(exe);
        c.arg(flag)
            .stdin(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        crate::platform::apply_spawn_flags(&mut c);
        let out = c
            .output()
            .map_err(|e| format!("cannot run {} {flag}: {e}", exe.display()))?;
        let names = parse_applets(&String::from_utf8_lossy(&out.stdout));
        if out.status.success() && !names.is_empty() {
            return Ok(names);
        }
    }
    Err(format!(
        "{} --list / --list-all printed no commands",
        exe.display()
    ))
}

/// 每行缩进不超过 2 个空格时取第一个词；只保留可作文件名的简单名字。
fn parse_applets(text: &str) -> Vec<String> {
    let mut names: Vec<String> = text
        .lines()
        .filter(|l| l.len() - l.trim_start().len() <= 2)
        .filter_map(|l| l.split_whitespace().next())
        .map(|s| s.trim_end_matches(std::env::consts::EXE_SUFFIX).to_string())
        .filter(|s| {
            !s.is_empty()
                && s.len() <= 32
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Git for Windows 的安装根目录（含 usr\bin 与 bin\bash.exe）：先按 PATH 里的 git.exe 往上找，
/// 再看默认安装位置。
fn git_root(path: &OsStr) -> Option<PathBuf> {
    let from_path = which_in(path, "git").and_then(|git| {
        git.ancestors()
            .skip(1)
            .take(4)
            .find(|d| d.join(r"usr\bin").is_dir() && d.join(r"bin\bash.exe").is_file())
            .map(Path::to_path_buf)
    });
    from_path.or_else(|| {
        ["ProgramW6432", "ProgramFiles", "LOCALAPPDATA"]
            .iter()
            .filter_map(std::env::var_os)
            .flat_map(|base| {
                let base = PathBuf::from(base);
                [base.join("Git"), base.join(r"Programs\Git")]
            })
            .find(|d| d.join(r"bin\bash.exe").is_file())
    })
}

/// Windows 上 `--shell bash` / `--shell sh` 使用的程序：Git Bash、MSYS2，或 PATH 里的 bash。
/// 不用 System32 / WindowsApps 里的 bash.exe：那是 WSL 的启动器，命令会跑在 Linux 里。
/// 返回 (程序路径, 来源)。
pub fn windows_bash(sh: bool) -> Option<(PathBuf, &'static str)> {
    let name = if sh { "sh.exe" } else { "bash.exe" };
    let path = std::env::var_os("PATH").unwrap_or_default();
    if let Some(root) = git_root(&path) {
        for sub in ["bin", r"usr\bin"] {
            let p = root.join(sub).join(name);
            if p.is_file() {
                return Some((p, "git"));
            }
        }
    }
    let msys = PathBuf::from(r"C:\msys64\usr\bin").join(name);
    if msys.is_file() {
        return Some((msys, "msys2"));
    }
    std::env::split_paths(&path)
        .map(|d| d.join(name))
        .find(|p| is_program(p) && !is_wsl_launcher(p))
        .map(|p| (p, "path"))
}

fn is_wsl_launcher(p: &Path) -> bool {
    let s = p.to_string_lossy().to_ascii_lowercase();
    s.contains(r"\windows\system32\") || s.contains(r"\windowsapps\")
}

/// PowerShell 命令前插入的脚本：`full` 模式下把 [`SHADOWED`] 里的名字改指向 POSIX 程序。
/// 用 AllScope 别名指向程序的完整路径：别名优先于函数和外部程序，退出码与 `$?` 照常传递，
/// 原生程序之间的管道也不受影响。Windows PowerShell 5.1 的内置别名本身是 AllScope，必须带上。
pub fn ps_prelude(p: &Posix, mode: PosixMode) -> String {
    if mode != PosixMode::Full {
        return String::new();
    }
    let mut s = String::new();
    for n in SHADOWED {
        if let Some(exe) = p.program(n) {
            s.push_str(&format!(
                "Set-Alias -Name {n} -Value '{}' -Force -Option AllScope -Scope Global\n",
                exe.to_string_lossy().replace('\'', "''")
            ));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "acx-toolchain-{tag}-{}-{}",
            std::process::id(),
            crate::util::random_hex(4)
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn touch(p: &Path, data: &[u8]) {
        std::fs::write(p, data).unwrap();
    }

    #[test]
    fn which_skips_empty_aliases_and_finds_tools() {
        let d = temp_dir("which");
        let sfx = std::env::consts::EXE_SUFFIX;
        touch(&d.join(format!("python{sfx}")), b"");
        touch(&d.join(format!("python3{sfx}")), b"");
        touch(&d.join(format!("git{sfx}")), b"x");
        let path = std::env::join_paths([&d]).unwrap();
        assert!(which_in(&path, "python").is_none());
        assert!(which_in(&path, "git").is_some());
        assert_eq!(dev_tools(&path), vec!["git"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn custom_dir_and_full_mode_aliases() {
        let d = temp_dir("custom");
        let sfx = std::env::consts::EXE_SUFFIX;
        for n in ["ls", "cat", "head", "sort"] {
            touch(&d.join(format!("{n}{sfx}")), b"x");
        }
        let home = temp_dir("home");
        let p = detect_posix(Some(&d), OsStr::new(""), &home)
            .unwrap()
            .unwrap();
        assert_eq!(p.kind, "custom");
        assert_eq!(ps_prelude(&p, PosixMode::Path), "");
        let pre = ps_prelude(&p, PosixMode::Full);
        assert!(pre.contains("Set-Alias -Name ls -Value '"), "{pre}");
        assert!(pre.contains("Set-Alias -Name sort"), "{pre}");
        // 没有对应程序的名字不改，PowerShell 原有命令照常可用
        assert!(!pre.contains("-Name rm "), "{pre}");
        assert_eq!(pre.lines().count(), 3);
        let empty = temp_dir("empty");
        assert!(detect_posix(Some(&empty), OsStr::new(""), &home).is_err());
        for x in [d, home, empty] {
            let _ = std::fs::remove_dir_all(x);
        }
    }

    #[test]
    fn applet_lists() {
        assert_eq!(
            parse_applets("ls\ncat\n[\nhead\n"),
            vec!["cat", "head", "ls"]
        );
        let winux = "  [            [ expression\n  arch         arch\n  basename     basename NAME\n               basename OPTION... NAME...\n";
        assert_eq!(parse_applets(winux), vec!["arch", "basename"]);
    }

    #[test]
    fn mode_parses_from_config_values() {
        #[derive(Deserialize)]
        struct T {
            m: PosixMode,
        }
        let p = |s: &str| toml::from_str::<T>(&format!("m = \"{s}\"")).map(|t| t.m);
        assert_eq!(p("off").unwrap(), PosixMode::Off);
        assert_eq!(p("path").unwrap(), PosixMode::Path);
        assert_eq!(p("full").unwrap(), PosixMode::Full);
        assert!(p("yes").is_err());
    }
}
