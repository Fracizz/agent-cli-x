//! Only owner-installed Linux programs with fixed arguments and isolated credentials.
use crate::{
    config,
    error::{AppError, Result},
    util,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct Action {
    uid: u32,
    gid: u32,
    program: PathBuf,
    args: Vec<String>,
}

fn load(home: &Path, name: &str) -> Result<(Action, String)> {
    config::validate_name(name, "action")?;
    let data = std::fs::read_to_string(home.join("actions").join(format!("{name}.toml")))
        .map_err(|_| AppError::denied("action unavailable"))?;
    let mut a: Action =
        toml::from_str(&data).map_err(|_| AppError::denied("invalid owner action"))?;
    if !a.program.is_absolute() || [a.uid, a.gid].iter().any(|n| matches!(*n, 0 | u32::MAX)) {
        return Err(AppError::denied(
            "expected absolute program and non-root action identity",
        ));
    }
    a.program = a
        .program
        .canonicalize()
        .map_err(|_| AppError::denied("missing action program"))?;
    let cfg = config::load_config(home)?;
    if !cfg!(target_os = "linux")
        || !cfg.policy.require_sandbox
        || !a.program.is_file()
        || cfg
            .policy
            .sandboxes
            .values()
            .any(|p| p.uid == a.uid || p.gid == a.gid)
        || cfg
            .workspaces
            .values()
            .any(|root| std::fs::canonicalize(root).map_or(true, |r| a.program.starts_with(r)))
    {
        return Err(AppError::denied(
            "use a separate action identity and a trusted program outside workspaces",
        ));
    }
    let hash = util::sha256_file(&a.program)
        .map_err(|_| AppError::denied("cannot verify action program"))?;
    Ok((a, util::sha256_hex(format!("{hash}:{data}").as_bytes())))
}

pub(crate) fn digest(home: &Path, name: &str) -> Result<String> {
    Ok(load(home, name)?.1)
}

pub(super) fn run(ctx: &super::Ctx, body: Value) -> Result<Value> {
    let name = body["action"]
        .as_str()
        .ok_or_else(|| AppError::bad_request("expected action"))?;
    config::validate_name(name, "action")?;
    if !ctx.restricted.as_ref().is_some_and(|p| p.sandbox)
        || !ctx.st.cfg.policy.require_sandbox
        || body.as_object().is_none_or(|o| o.len() != 1)
    {
        return Err(AppError::denied("named actions require an isolated caller"));
    }
    let result = invoke(ctx, name);
    ctx.st.audit.log(
        &ctx.ip,
        &ctx.caller,
        "action",
        result.as_ref().is_ok_and(|v| v["code"] == 0),
        json!({"action":name,"code":result.as_ref().ok().map(|v|&v["code"])}),
    );
    result
}

#[cfg(not(target_os = "linux"))]
fn invoke(_: &super::Ctx, _: &str) -> Result<Value> {
    Err(AppError::denied("actions require Linux"))
}

#[cfg(target_os = "linux")]
fn invoke(ctx: &super::Ctx, name: &str) -> Result<Value> {
    use std::{
        io::Read,
        os::unix::process::CommandExt,
        process::{Command, Stdio},
        time::{Duration, Instant},
    };
    let home = &ctx.st.home;
    let allowed = || -> Result<String> {
        let t = config::load_tokens(home)?;
        let now = util::unix_now();
        let e = t
            .tokens
            .get(&ctx.caller)
            .filter(|e| {
                e.enabled(crate::policy::Scope::Exec, now)
                    && e.enabled(crate::policy::Scope::Network, now)
                    && ctx
                        .permit
                        .as_ref()
                        .is_some_and(|held| crate::policy::permit(e, now).covers(held))
            })
            .ok_or_else(|| AppError::denied("authorization withdrawn"))?;
        e.actions
            .get(name)
            .filter(|l| now < l.until)
            .map(|l| l.digest.clone())
            .ok_or_else(|| AppError::denied("no active grant for this action"))
    };
    let expected = allowed()?;
    let (spec, digest) = load(home, name)?;
    if digest != expected || allowed()? != expected {
        return Err(AppError::denied("action changed; grant again"));
    }
    let mut cmd = Command::new(spec.program);
    cmd.args(spec.args)
        .uid(spec.uid)
        .gid(spec.gid)
        .current_dir("/")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", "/nonexistent")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    crate::platform::apply_spawn_flags(&mut cmd);
    // SAFETY: prctl is a direct syscall with no pointer arguments.
    unsafe {
        cmd.pre_exec(|| {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0 {
                Ok(())
            } else {
                Err(std::io::Error::last_os_error())
            }
        });
    }
    let mut child = cmd
        .spawn()
        .map_err(|_| AppError::io("failed to start owner action"))?;
    let kill = crate::platform::KillHandle::attach(&child);
    let started = Instant::now();
    let (tx, rx) = std::sync::mpsc::channel();
    let out = child.stdout.take().unwrap();
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = out.take(65537).read_to_end(&mut bytes);
        let _ = tx.send(bytes);
    });
    loop {
        if started.elapsed() > Duration::from_secs(60) || allowed().as_ref().ok() != Some(&expected)
        {
            kill.kill(&mut child);
            let _ = child.wait();
            return Err(AppError::denied(
                "action timed out or authorization withdrawn",
            ));
        }
        if let Some(status) = child.try_wait()? {
            let bytes = rx
                .recv_timeout(Duration::from_secs(1))
                .map_err(|_| AppError::io("action output not closed"))?;
            return Ok(json!({"action":name,"code":status.code().unwrap_or(1),
                "stdout":String::from_utf8_lossy(&bytes[..bytes.len().min(65536)]),"truncated":bytes.len()>65536}));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
