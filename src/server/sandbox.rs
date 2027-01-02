//! Opt-in Linux sandbox. Only the owner can select mounts and execution IDs.
use super::workspace::Workspaces;
use crate::config::{Config, SandboxPolicy};
use crate::error::{AppError, Result};
use crate::platform::Shell;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

const BWRAP: &str = "/usr/bin/bwrap";

#[derive(Serialize, Deserialize)]
pub(super) struct Sandbox {
    pub root: PathBuf,
    #[serde(default)]
    pub read_only: bool,
    pub policy: SandboxPolicy,
}

fn unavailable() -> AppError {
    AppError::denied(
        "sandbox unavailable: owner must check Linux, /usr/bin/bwrap and the project policy",
    )
}

pub(crate) fn check(cfg: &Config, ws: &Workspaces, home: &Path, name: &str) -> Result<()> {
    let policy = cfg.policy.sandboxes.get(name).ok_or_else(unavailable)?;
    policy.validate()?;
    let root = ws
        .list()
        .find(|(n, _)| *n == name)
        .map(|(_, p)| p)
        .ok_or_else(unavailable)?;
    let state = std::fs::canonicalize(home).map_err(|_| unavailable())?;
    // A project must be separate from both agent state and the system mounts.
    let system = ["/usr", "/bin", "/lib", "/lib64", "/sbin", "/etc"];
    let protected = ["/root", "/dev", "/proc", "/sys", "/run"];
    if ws.is_auto()
        || !Path::new(BWRAP).is_file()
        || matches!(
            root.to_str(),
            None | Some("/" | "/tmp" | "/home" | "/var" | "/srv" | "/opt")
        )
        || system
            .iter()
            .any(|d| root.starts_with(d) || state.starts_with(d))
        || protected.iter().any(|d| root.starts_with(d))
        || state.starts_with(root)
        || root.starts_with(&state)
        || crate::config::user_home()
            .and_then(|h| h.canonicalize().ok())
            .is_some_and(|h| h.starts_with(root))
    {
        return Err(unavailable());
    }
    #[cfg(target_os = "linux")]
    {
        // SAFETY: these libc getters have no preconditions.
        if unsafe { libc::geteuid() == policy.uid || libc::getegid() == policy.gid } {
            return Err(unavailable());
        }
    }
    Ok(())
}

impl Sandbox {
    #[cfg(not(target_os = "linux"))]
    pub fn command(&self, _: Shell, _: &str, _: &Path) -> Result<Command> {
        Err(unavailable())
    }

    #[cfg(target_os = "linux")]
    pub fn command(&self, shell: Shell, cmd: &str, cwd: &Path) -> Result<Command> {
        use crate::config::SandboxNetwork;
        use std::os::unix::process::CommandExt;
        self.policy.validate()?;
        let program = match shell {
            Shell::Sh => "/bin/sh",
            Shell::Bash => "/bin/bash",
            _ => return Err(AppError::denied("sandbox supports sh and bash only")),
        };
        let rel = cwd.strip_prefix(&self.root).map_err(|_| unavailable())?;
        if rel.to_str().is_none() || self.root.canonicalize().ok().as_ref() != Some(&self.root) {
            return Err(unavailable());
        }
        // Use fixed executable paths and separate arguments. CommandExt::uid also
        // clears supplementary groups. The launcher receives only the build environment.
        let mut c = Command::new(BWRAP);
        c.current_dir("/")
            .env_clear()
            .uid(self.policy.uid)
            .gid(self.policy.gid)
            .args([
                "--die-with-parent",
                "--new-session",
                "--unshare-user",
                "--unshare-pid",
                "--unshare-ipc",
                "--unshare-uts",
                "--cap-drop",
                "ALL",
                "--ro-bind",
                "/usr",
                "/usr",
            ]);
        if self.policy.nested_container {
            // The outer rootless container owns DNS and the hostname. Do not
            // expose its procfs, devpts, credentials, service state or home.
            c.args(["--dir", "/proc", "--dir", "/dev"]);
            for device in [
                "/dev/null",
                "/dev/zero",
                "/dev/full",
                "/dev/random",
                "/dev/urandom",
            ] {
                c.args(["--dev-bind", device, device]);
            }
            for dir in ["/opt/rustup/toolchains", "/opt/cargo/bin", "/opt/uv/bin"] {
                c.args(["--ro-bind-try", dir, dir]);
            }
            // The image can provide one read-only toolchain without rustup
            // needing /proc/self/exe or an owner home.
            if Path::new("/usr/share/agent-cli-x/rust/bin").is_dir() {
                c.args([
                    "--setenv",
                    "PATH",
                    "/usr/share/agent-cli-x/rust/bin:/usr/local/bin:/usr/bin:/bin",
                    "--setenv",
                    "LD_LIBRARY_PATH",
                    "/usr/share/agent-cli-x/rust/lib",
                    "--setenv",
                    "RUSTFLAGS",
                    "-C link-arg=-fuse-ld=bfd",
                ]);
            }
            c.args([
                "--setenv",
                "GOROOT",
                "/usr/local/go",
                "--setenv",
                "GOTELEMETRY",
                "off",
            ]);
        } else {
            c.args([
                "--disable-userns",
                "--hostname",
                "sandbox",
                "--proc",
                "/proc",
                "--dev",
                "/dev",
            ]);
        }
        for d in ["/bin", "/lib", "/lib64", "/sbin"] {
            if Path::new(d).is_dir() {
                c.args(["--ro-bind", d, d]);
            }
        }
        for f in [
            "/etc/ld.so.cache",
            "/etc/localtime",
            "/etc/ssl/certs",
            "/etc/ca-certificates",
            "/etc/alternatives",
        ] {
            c.args(["--ro-bind-try", f, f]);
        }
        match self.policy.network {
            SandboxNetwork::None => {
                c.arg("--unshare-net");
            }
            SandboxNetwork::Inherit => {
                if self.policy.nested_container {
                    c.args([
                        "--ro-bind",
                        "/usr/share/agent-cli-x/resolv.conf",
                        "/etc/resolv.conf",
                    ]);
                } else {
                    c.args(["--ro-bind-try", "/etc/resolv.conf", "/etc/resolv.conf"]);
                }
            }
        }
        c.args([
            "--tmpfs",
            "/tmp",
            "--tmpfs",
            "/home/dev",
            if self.read_only {
                "--ro-bind"
            } else {
                "--bind"
            },
        ])
        .arg(&self.root)
        .arg("/work");
        if self.policy.nested_container {
            c.args(["--chmod", "0555", "/"]);
        } else {
            c.args(["--remount-ro", "/"]);
        }
        c.arg("--chdir")
            .arg(Path::new("/work").join(rel))
            .args(["--", program, "-c", cmd]);
        let cpu = self.policy.cpu_seconds.map(libc::rlim_t::from);
        let memory = self
            .policy
            .address_space_mb
            .map(|m| {
                libc::rlim_t::from(m)
                    .checked_mul(1024 * 1024)
                    .ok_or_else(unavailable)
            })
            .transpose()?;
        // SAFETY: only async-signal-safe system calls and errno access after fork.
        unsafe {
            c.pre_exec(move || {
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                for (resource, limit) in [(libc::RLIMIT_CPU, cpu), (libc::RLIMIT_AS, memory)] {
                    if let Some(n) = limit {
                        let limit = libc::rlimit {
                            rlim_cur: n,
                            rlim_max: n,
                        };
                        if libc::setrlimit(resource, &limit) != 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                    }
                }
                Ok(())
            });
        }
        crate::platform::apply_spawn_flags(&mut c);
        Ok(c)
    }
}
