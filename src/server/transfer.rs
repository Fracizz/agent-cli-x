//! put / get：文件或目录传输（格式见 frame.rs）。
//! 语义同 `cp -r`：目标是已存在目录时，源放到它下面；否则目标就是源的新路径。

use super::backup::Op;
use super::workspace::Access;
use super::Ctx;
use crate::error::{AppError, Result};
use crate::{
    frame, http,
    policy::{Monitor, Scope},
    util,
};
use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use serde::Deserialize;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};

fn join_rel(a: &str, b: &str) -> String {
    match (a.is_empty(), b.is_empty()) {
        (true, _) => b.to_string(),
        (_, true) => a.to_string(),
        _ => format!("{a}/{b}"),
    }
}

/// 名称必须是单个合法路径段。
fn single_name(v: &Value) -> Result<String> {
    let name = v.as_str().unwrap_or_default();
    let parts = frame::safe_rel(name)?;
    if parts.len() != 1 {
        return Err(AppError::bad_request(format!("invalid name `{name}`")));
    }
    Ok(parts[0].clone())
}

pub fn exclude_set(globs: &[String]) -> Result<GlobSet> {
    let mut b = GlobSetBuilder::new();
    for g in globs {
        let glob = GlobBuilder::new(g)
            .literal_separator(false)
            .case_insensitive(cfg!(windows))
            .build()
            .map_err(|e| AppError::bad_request(format!("invalid --exclude `{g}`: {e}")))?;
        b.add(glob);
    }
    b.build().map_err(|e| AppError::bad_request(e.to_string()))
}

/// 排除规则匹配相对路径本身或其中任一路径段（`node_modules` 可排除任意层级的该目录）。
pub fn excluded(set: &GlobSet, rel: &str) -> bool {
    !set.is_empty() && (set.is_match(rel) || rel.split('/').any(|seg| set.is_match(seg)))
}

#[cfg(unix)]
fn set_exec(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(m) = fs::metadata(p) {
        let mut perm = m.permissions();
        perm.set_mode(perm.mode() | 0o111);
        let _ = fs::set_permissions(p, perm);
    }
}
#[cfg(not(unix))]
fn set_exec(_p: &Path) {}

fn copy_authorized<R: Read, W: Write>(
    access: &mut Monitor<'_>,
    input: &mut R,
    out: &mut W,
    mut n: u64,
) -> Result<()> {
    while n > 0 {
        access.check()?;
        let chunk = n.min(256 * 1024);
        frame::copy_exact(input, out, chunk)?;
        n -= chunk;
    }
    access.check()
}

// ---------------- put ----------------

/// `len` 为 None 时请求体长度未知（cp 中转的帧流）：读到结束帧为止，总量仍受 max_transfer_mb 限制。
pub fn put<S: Read + Write>(ctx: &Ctx, len: Option<u64>, conn: &mut BufReader<S>) {
    let mut op: Option<Op> = None;
    let limit = len.unwrap_or_else(|| max_put_bytes(ctx));
    let (res, remaining) = {
        let mut body = conn.by_ref().take(limit);
        let res = put_inner(ctx, limit, &mut body, &mut op);
        // 读完剩余请求体再回错误：否则连接带着未读数据关闭会触发 TCP RST，
        // 客户端可能在读到错误响应之前就收到“连接被重置”。超过传输上限的请求不读，直接断开。
        if res.is_err() && len.is_some_and(|n| n <= max_put_bytes(ctx)) {
            let _ = std::io::copy(&mut body, &mut std::io::sink());
        }
        (res, body.limit())
    };
    // 长度未知的流（cp 中转）不知道还剩多少：先回错误，再读掉对方仍在发送的数据直到它停止；
    // 中转方发现已有响应就会停止发送并关闭写方向。
    let drain_after = res.is_err() && len.is_none();
    let op_id = op.as_ref().filter(|o| !o.is_empty()).map(|o| o.id.clone());
    if let Some(o) = op {
        o.finish();
    }
    let w = conn.get_mut();
    match res {
        Ok(mut v) => {
            v["op_id"] = json!(op_id);
            ctx.recovery_hint(&mut v);
            ctx.st
                .audit
                .log(&ctx.ip, &ctx.caller, "put", true, v.clone());
            let _ = http::write_json(w, 200, &v);
        }
        Err(mut e) => {
            if let Some(id) = &op_id {
                if ctx.restricted.is_some() {
                    e.message
                        .push_str(&format!(" (partial write, owner can recover op_id={id})"));
                } else {
                    e.message
                        .push_str(&format!(" (written part can be undone with rollback {id})"));
                }
            }
            ctx.st.audit.log(
                &ctx.ip,
                &ctx.caller,
                "put",
                false,
                json!({"error": e.to_string()}),
            );
            let _ = http::write_error(w, &e);
        }
    }
    if drain_after {
        let _ = std::io::copy(&mut conn.by_ref().take(remaining), &mut std::io::sink());
    }
}

/// put 请求体上限：max_transfer_mb 再留 1 MB 给帧头。
fn max_put_bytes(ctx: &Ctx) -> u64 {
    ctx.st.cfg.policy.max_transfer_mb * 1024 * 1024 + 1024 * 1024
}

fn put_inner<R: BufRead>(
    ctx: &Ctx,
    len: u64,
    mut body: &mut R,
    op: &mut Option<Op>,
) -> Result<Value> {
    let max = ctx.st.cfg.policy.max_transfer_mb * 1024 * 1024;
    if len > max_put_bytes(ctx) {
        return Err(AppError::bad_request(format!(
            "transfer exceeds max_transfer_mb ({} MB)",
            ctx.st.cfg.policy.max_transfer_mb
        )));
    }
    let mut permit = Monitor::transfer(ctx, Scope::Upload);
    let meta = frame::read_header(&mut body)?;
    permit.check()?;
    let dest = meta["dest"].as_str().unwrap_or_default().to_string();
    let kind = meta["kind"].as_str().unwrap_or_default().to_string();
    let name = single_name(&meta["name"])?;
    // 目标本身只做路径解析，权限按下面每个条目实际是新建还是覆盖逐个检查
    let dest_r = ctx.ws.resolve_unchecked(&dest)?;
    // into（sync）：目标就是源目录本身，在其中增量更新，不再放到同名子目录下
    let into = meta["into"] == true;
    if into && (kind != "d" || dest_r.abs.is_file()) {
        return Err(AppError::conflict(format!(
            "{} is a file; sync needs a directory target",
            dest_r.display()
        )));
    }
    let base_rel = if !into && dest_r.exists && dest_r.abs.is_dir() {
        join_rel(&dest_r.rel, &name)
    } else {
        dest_r.rel.clone()
    };
    if base_rel.is_empty() && !into {
        return Err(AppError::bad_request(
            "cannot overwrite the workspace root itself",
        ));
    }
    if kind != "f" && kind != "d" {
        return Err(AppError::bad_request("unknown source type"));
    }
    let ws = dest_r.ws.clone();
    *op = Some(Op::new(ctx)?);
    let (mut files, mut dirs, mut bytes, mut deleted) = (0u64, 0u64, 0u64, 0u64);
    loop {
        let h = frame::read_header(&mut body)?;
        permit.check()?;
        if h["end"] == true {
            break;
        }
        let parts = frame::safe_rel(h["p"].as_str().unwrap_or_default())?;
        let r = ctx
            .ws
            .resolve_unchecked(&format!("{ws}:{}", join_rel(&base_rel, &parts.join("/"))))?;
        match h["k"].as_str() {
            Some("d") => {
                if !r.exists {
                    ctx.ws.check(&r, Access::Create)?;
                }
                if r.abs.is_file() {
                    return Err(AppError::conflict(format!(
                        "{} already exists",
                        r.display()
                    )));
                }
                match op.as_mut() {
                    Some(o) => o.create_dirs(&r.root, &r.abs, &r.ws)?,
                    None => fs::create_dir_all(&r.abs)?,
                }
                dirs += 1;
            }
            Some("f") => {
                let n = h["n"]
                    .as_u64()
                    .ok_or_else(|| AppError::bad_request("file frame missing size"))?;
                bytes += n;
                if bytes > max {
                    return Err(AppError::bad_request("transfer exceeds max_transfer_mb"));
                }
                if r.abs.is_dir() {
                    return Err(AppError::conflict(format!(
                        "{} is a directory",
                        r.display()
                    )));
                }
                let access = if r.exists {
                    Access::Update
                } else {
                    Access::Create
                };
                ctx.ws.check(&r, access)?;
                let parent = r
                    .abs
                    .parent()
                    .ok_or_else(|| AppError::bad_request("invalid path"))?
                    .to_path_buf();
                match op.as_mut() {
                    Some(o) => o.create_dirs(&r.root, &parent, &r.ws)?,
                    None => fs::create_dir_all(&parent)?,
                }
                let fname = r
                    .abs
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let tmp = parent.join(format!(".{fname}.agent-cli-x-{}.tmp", util::random_hex(4)));
                let written = (|| -> Result<()> {
                    let mut f = File::create(&tmp)?;
                    copy_authorized(&mut permit, &mut body, &mut f, n)?;
                    f.sync_all()?;
                    Ok(())
                })();
                if let Err(e) = written {
                    let _ = fs::remove_file(&tmp);
                    return Err(e);
                }
                if let Some(o) = op.as_mut() {
                    o.add(&r.abs, &r.display())?;
                }
                if let Err(e) = fs::rename(&tmp, &r.abs) {
                    let _ = fs::remove_file(&tmp);
                    return Err(e.into());
                }
                if h["x"] == true {
                    set_exec(&r.abs);
                }
                files += 1;
            }
            // 删除帧（仅 sync）：只删文件，先备份，可 rollback；已不存在的跳过
            Some("rm") if into => {
                if !r.exists || !r.abs.is_file() {
                    continue;
                }
                ctx.ws.check(&r, Access::Delete)?;
                if let Some(o) = op.as_mut() {
                    o.add(&r.abs, &r.display())?;
                }
                fs::remove_file(&r.abs)?;
                deleted += 1;
            }
            _ => return Err(AppError::bad_request("unknown entry type")),
        }
    }
    let mut v =
        json!({"dest": format!("{ws}:{base_rel}"), "files": files, "dirs": dirs, "bytes": bytes});
    if into {
        v["deleted"] = json!(deleted);
    }
    Ok(v)
}

// ---------------- sync ----------------

/// 单次 sync 清单的文件数上限（请求体也受 max_write_kb 限制）。
const SYNC_MAX_FILES: usize = 200_000;
/// 响应里列出的无权限路径数上限（总数另给）。
const SYNC_DENIED_LIST: usize = 20;

#[derive(Deserialize)]
struct SyncReq {
    dest: String,
    /// [相对路径, 大小, sha256]
    files: Vec<(String, u64, String)>,
    #[serde(default)]
    delete: bool,
    #[serde(default)]
    exclude: Vec<String>,
    /// 2：只返回远端状态，由调用方按上次同步记录做三方比对（0.0.24 起）
    #[serde(default)]
    v: u8,
    /// 方向为对端 → 本地
    #[serde(default)]
    pull: bool,
    /// 调用方有上次同步的记录：需要远端文件的完整 sha256
    #[serde(default)]
    known: bool,
}

/// Windows 文件名不区分大小写：比较清单与远端文件时统一键。
fn sync_key(rel: &str) -> String {
    if cfg!(windows) {
        rel.to_lowercase()
    } else {
        rel.to_string()
    }
}

/// sync 第一步：对比调用方的文件清单与目标目录，返回需要上传的条目（清单下标）与需要删除的文件。
/// 大小相同的文件才计算 sha256；无权限的路径跳过并报告。远端遍历遵守其 .gitignore、跳过 .git
/// 与黑名单路径，所以远端的构建产物、依赖目录等被忽略的文件不会被 `--delete` 删掉。
pub fn sync_plan(ctx: &Ctx, body: Value) -> Result<Value> {
    let req: SyncReq = serde_json::from_value(body)
        .map_err(|e| AppError::bad_request(format!("bad params: {e}")))?;
    if ctx
        .restricted
        .as_ref()
        .is_some_and(|p| if req.pull { !p.download } else { !p.upload })
    {
        return Err(AppError::denied("restricted token: sync direction denied"));
    }
    if req.files.len() > SYNC_MAX_FILES {
        return Err(AppError::bad_request(format!(
            "{} files exceed the sync limit of {SYNC_MAX_FILES}; narrow with --exclude or sync subdirectories",
            req.files.len()
        )));
    }
    let dest = ctx.ws.resolve_unchecked(&req.dest)?;
    if dest.abs.is_file() {
        return Err(AppError::conflict(format!(
            "{} is a file; sync needs a directory target",
            dest.display()
        )));
    }
    if dest.exists {
        ctx.ws.check(&dest, Access::Read)?;
    } else if req.pull {
        return Err(AppError::not_found(format!(
            "not found: {}",
            dest.display()
        )));
    } else {
        ctx.ws.check(&dest, Access::Create)?;
    }
    if req.v >= 2 {
        return sync_state(ctx, &req, &dest);
    }
    let mut upload = Vec::new();
    let mut denied = Vec::new();
    let mut unchanged = 0u64;
    let mut wanted = std::collections::HashSet::new();
    for (i, (p, n, sha)) in req.files.iter().enumerate() {
        let parts = frame::safe_rel(p)?;
        if parts.is_empty() {
            return Err(AppError::bad_request("empty path in sync manifest"));
        }
        let rel = parts.join("/");
        wanted.insert(sync_key(&rel));
        let spec = format!("{}:{}", dest.ws, join_rel(&dest.rel, &rel));
        let Ok(r) = ctx.ws.resolve_unchecked(&spec) else {
            denied.push(rel);
            continue;
        };
        if r.exists && r.abs.is_file() && ctx.ws.check(&r, Access::Read).is_ok() {
            let same = fs::metadata(&r.abs).is_ok_and(|m| m.len() == *n)
                && util::sha256_file(&r.abs).is_ok_and(|h| h.eq_ignore_ascii_case(sha));
            if same {
                unchanged += 1;
                continue;
            }
        }
        let access = if r.exists {
            Access::Update
        } else {
            Access::Create
        };
        if ctx.ws.check(&r, access).is_err() {
            denied.push(rel);
            continue;
        }
        upload.push(i);
    }
    let mut delete = Vec::new();
    let mut delete_denied = 0u64;
    if req.delete && dest.exists {
        let ex = exclude_set(&req.exclude)?;
        let view = std::sync::Arc::clone(&ctx.ws);
        let (ws, root) = (dest.ws.clone(), dest.root.clone());
        let walker = ignore::WalkBuilder::new(&dest.abs)
            .hidden(false)
            .git_ignore(true)
            .git_exclude(true)
            .git_global(false)
            .require_git(false)
            .parents(true)
            .sort_by_file_name(|a, b| a.cmp(b))
            .filter_entry(move |e| {
                e.file_name() != ".git" && view.denied_by(&ws, &root, e.path()).is_none()
            })
            .build();
        for item in walker.flatten() {
            if !item.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let rel = item
                .path()
                .strip_prefix(&dest.abs)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if rel.is_empty() || wanted.contains(&sync_key(&rel)) || excluded(&ex, &rel) {
                continue;
            }
            let display = format!("{}:{}", dest.ws, join_rel(&dest.rel, &rel));
            if ctx
                .ws
                .check_abs(&dest.ws, &dest.root, item.path(), &display, Access::Delete)
                .is_ok()
            {
                delete.push(rel);
            } else {
                delete_denied += 1;
            }
        }
    }
    let denied_count = denied.len();
    denied.truncate(SYNC_DENIED_LIST);
    Ok(json!({
        "dest": dest.display(),
        "upload": upload,
        "delete": delete,
        "unchanged": unchanged,
        "denied": denied,
        "denied_count": denied_count,
        "delete_denied": delete_denied,
    }))
}

/// 远端文件的 sha256；`hash` 为假且大小与清单不同时只标记 "~"（内容必然不同）。
fn remote_hash(path: &Path, want_size: Option<u64>, hash: bool) -> Value {
    let Ok(m) = fs::metadata(path) else {
        return json!("!");
    };
    if !hash && want_size.is_some_and(|n| n != m.len()) {
        return json!("~");
    }
    match util::sha256_file(path) {
        Ok(h) => json!(h),
        Err(_) => json!("!"),
    }
}

/// sync v2：返回清单中每个文件在对端的状态（与 files 对齐：null 不存在，sha256，"~" 大小不同，
/// "!" 无权限或不可读），以及对端多出的文件 `[路径, 大小, sha256|"~", 可删除]`。
/// 是否上传、下载、删除或报冲突由调用方结合上次同步记录决定，服务端只做事实查询。
fn sync_state(ctx: &Ctx, req: &SyncReq, dest: &super::workspace::Resolved) -> Result<Value> {
    let mut remote = Vec::with_capacity(req.files.len());
    let mut wanted = std::collections::HashSet::new();
    for (p, n, sha) in &req.files {
        let parts = frame::safe_rel(p)?;
        if parts.is_empty() {
            return Err(AppError::bad_request("empty path in sync manifest"));
        }
        let rel = parts.join("/");
        wanted.insert(sync_key(&rel));
        let spec = format!("{}:{}", dest.ws, join_rel(&dest.rel, &rel));
        let Ok(r) = ctx.ws.resolve_unchecked(&spec) else {
            remote.push(json!("!"));
            continue;
        };
        if !r.exists {
            let ok = req.pull || ctx.ws.check(&r, Access::Create).is_ok();
            remote.push(if ok { Value::Null } else { json!("!") });
            continue;
        }
        if !r.abs.is_file() || ctx.ws.check(&r, Access::Read).is_err() {
            remote.push(json!("!"));
            continue;
        }
        let h = remote_hash(&r.abs, Some(*n), req.known);
        // 推送时内容不同又不能覆盖：按无权限处理
        let writable = req.pull
            || h.as_str().is_some_and(|x| x.eq_ignore_ascii_case(sha))
            || ctx.ws.check(&r, Access::Update).is_ok();
        remote.push(if writable { h } else { json!("!") });
    }
    let mut extra = Vec::new();
    if dest.exists && (req.delete || req.pull || req.known) {
        let ex = exclude_set(&req.exclude)?;
        let view = std::sync::Arc::clone(&ctx.ws);
        let (ws, root) = (dest.ws.clone(), dest.root.clone());
        let walker = ignore::WalkBuilder::new(&dest.abs)
            .hidden(false)
            .git_ignore(true)
            .git_exclude(true)
            .git_global(false)
            .require_git(false)
            .parents(true)
            .sort_by_file_name(|a, b| a.cmp(b))
            .filter_entry(move |e| {
                e.file_name() != ".git" && view.denied_by(&ws, &root, e.path()).is_none()
            })
            .build();
        // 推送且不删除时只需知道有哪些新文件，不必计算哈希
        let hash = req.known && (req.delete || req.pull);
        for item in walker.flatten() {
            if !item.file_type().is_some_and(|t| t.is_file()) {
                continue;
            }
            let rel = item
                .path()
                .strip_prefix(&dest.abs)
                .map(|p| p.to_string_lossy().replace('\\', "/"))
                .unwrap_or_default();
            if rel.is_empty() || wanted.contains(&sync_key(&rel)) || excluded(&ex, &rel) {
                continue;
            }
            if extra.len() >= SYNC_MAX_FILES {
                return Err(AppError::bad_request(format!(
                    "the peer directory has more than {SYNC_MAX_FILES} extra files; narrow with --exclude or sync subdirectories"
                )));
            }
            let display = format!("{}:{}", dest.ws, join_rel(&dest.rel, &rel));
            let access = if req.pull {
                Access::Read
            } else {
                Access::Delete
            };
            let allowed = ctx
                .ws
                .check_abs(&dest.ws, &dest.root, item.path(), &display, access)
                .is_ok();
            if req.pull && !allowed {
                continue;
            }
            let size = item.metadata().map(|m| m.len()).unwrap_or(0);
            let h = if hash {
                remote_hash(item.path(), None, true)
            } else {
                json!("~")
            };
            extra.push(json!([rel, size, h, allowed]));
        }
    }
    Ok(json!({"v": 2, "dest": dest.display(), "remote": remote, "extra": extra}))
}

// ---------------- get ----------------

#[derive(Deserialize)]
struct GetReq {
    src: String,
    #[serde(default)]
    exclude: Vec<String>,
    /// 只取目录 `src` 下的这些文件（相对路径，sync --pull 用）；缺失或被拒绝的跳过
    #[serde(default)]
    files: Option<Vec<String>>,
}

struct Entry {
    rel: String,
    abs: PathBuf,
    dir: bool,
}

#[cfg(unix)]
fn is_exec(m: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}
#[cfg(not(unix))]
fn is_exec(_m: &fs::Metadata) -> bool {
    false
}

pub fn get<W: Write>(ctx: &Ctx, body: Value, w: &mut W) {
    let prep = (|| -> Result<(String, String, Vec<Entry>)> {
        let req: GetReq =
            serde_json::from_value(body).map_err(|e| AppError::bad_request(e.to_string()))?;
        let r = ctx.ws.resolve(&req.src)?;
        if !r.exists {
            return Err(AppError::not_found(format!("not found: {}", r.display())));
        }
        let ex = exclude_set(&req.exclude)?;
        let name = r
            .abs
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| r.ws.clone());
        let mut entries = Vec::new();
        if r.abs.is_file() {
            entries.push(Entry {
                rel: String::new(),
                abs: r.abs.clone(),
                dir: false,
            });
            return Ok(("f".into(), name, entries));
        }
        entries.push(Entry {
            rel: String::new(),
            abs: r.abs.clone(),
            dir: true,
        });
        if let Some(list) = &req.files {
            for p in list {
                let parts = frame::safe_rel(p)?;
                let abs = parts.iter().fold(r.abs.clone(), |a, c| a.join(c));
                let rel = parts.join("/");
                if rel.is_empty()
                    || !abs.is_file()
                    || excluded(&ex, &rel)
                    || ctx.ws.denied_by(&r.ws, &r.root, &abs).is_some()
                {
                    continue;
                }
                entries.push(Entry {
                    rel,
                    abs,
                    dir: false,
                });
            }
            return Ok(("d".into(), name, entries));
        }
        let mut stack = vec![(r.abs.clone(), String::new())];
        while let Some((dir, rel)) = stack.pop() {
            let mut children: Vec<_> = fs::read_dir(&dir)?.flatten().collect();
            children.sort_by_key(|e| e.file_name());
            for c in children {
                let Ok(ft) = c.file_type() else { continue };
                if ft.is_symlink() {
                    continue;
                }
                let crel = join_rel(&rel, &c.file_name().to_string_lossy());
                let cabs = c.path();
                if excluded(&ex, &crel) || ctx.ws.denied_by(&r.ws, &r.root, &cabs).is_some() {
                    continue;
                }
                if ft.is_dir() {
                    entries.push(Entry {
                        rel: crel.clone(),
                        abs: cabs.clone(),
                        dir: true,
                    });
                    stack.push((cabs, crel));
                } else if ft.is_file() {
                    entries.push(Entry {
                        rel: crel,
                        abs: cabs,
                        dir: false,
                    });
                }
            }
        }
        Ok(("d".into(), name, entries))
    })();
    let (kind, name, entries) = match prep {
        Ok(x) => x,
        Err(e) => {
            let _ = http::write_error(w, &e);
            return;
        }
    };
    if http::write_head(w, 200, "application/octet-stream").is_err() {
        return;
    }
    let max = ctx.st.cfg.policy.max_transfer_mb * 1024 * 1024;
    let mut streaming_file = false;
    let res = (|| -> Result<(u64, u64)> {
        let mut permit = Monitor::transfer(ctx, Scope::Download);
        permit.check()?;
        frame::write_header(w, &json!({"kind": kind, "name": name}))?;
        let (mut files, mut bytes) = (0u64, 0u64);
        for e in &entries {
            permit.check()?;
            if e.dir {
                frame::write_header(w, &json!({"p": e.rel, "k": "d"}))?;
                continue;
            }
            let Ok(mut f) = File::open(&e.abs) else {
                continue;
            };
            let m = f.metadata()?;
            let n = m.len();
            bytes += n;
            if bytes > max {
                return Err(AppError::bad_request(format!(
                    "transfer exceeds max_transfer_mb ({} MB); narrow with --exclude",
                    ctx.st.cfg.policy.max_transfer_mb
                )));
            }
            frame::write_header(w, &json!({"p": e.rel, "k": "f", "n": n, "x": is_exec(&m)}))?;
            streaming_file = true;
            copy_authorized(&mut permit, &mut f, w, n)?;
            streaming_file = false;
            files += 1;
        }
        frame::write_header(w, &json!({"end": true, "files": files, "bytes": bytes}))?;
        w.flush()?;
        Ok((files, bytes))
    })();
    match res {
        Ok((files, bytes)) => ctx.st.audit.log(
            &ctx.ip,
            &ctx.caller,
            "get",
            true,
            json!({"files": files, "bytes": bytes, "name": name}),
        ),
        Err(e) => {
            // A receiver still reading file bytes would treat an error header as payload.
            if !streaming_file {
                let _ = frame::write_header(w, &http::error_json(&e));
            }
            ctx.st.audit.log(
                &ctx.ip,
                &ctx.caller,
                "get",
                false,
                json!({"error": e.to_string()}),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exclude_matches_segments() {
        let set = exclude_set(&["node_modules".into(), "*.log".into()]).unwrap();
        assert!(excluded(&set, "web/node_modules/x.js"));
        assert!(excluded(&set, "a/b/run.log"));
        assert!(!excluded(&set, "src/main.rs"));
        assert!(!excluded(&exclude_set(&[]).unwrap(), "x"));
    }
}
