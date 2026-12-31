//! put / get 的客户端部分：本地遍历与落盘（格式见 frame.rs）。

use super::Client;
use crate::error::{AppError, Result};
use crate::frame;
use crate::http;
use crate::server::transfer::{exclude_set, excluded};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(300);

#[cfg(unix)]
fn is_exec(m: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    m.permissions().mode() & 0o111 != 0
}
#[cfg(not(unix))]
fn is_exec(_m: &fs::Metadata) -> bool {
    false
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

struct Item {
    header: Vec<u8>,
    file: Option<(PathBuf, u64)>,
}

pub fn put(client: &Client, local: &Path, dest: &str, exclude: &[String]) -> Result<Value> {
    let canon = dunce::canonicalize(local)
        .map_err(|e| AppError::not_found(format!("invalid local path {}: {e}", local.display())))?;
    let name = canon
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .ok_or_else(|| {
            AppError::bad_request("cannot determine source name (cannot upload a drive root)")
        })?;
    let ex = exclude_set(exclude)?;
    let mut items = Vec::new();
    let mut skipped_links = 0usize;
    let kind = if canon.is_file() {
        let m = fs::metadata(&canon)?;
        items.push(Item {
            header: frame::header_bytes(
                &json!({"p": "", "k": "f", "n": m.len(), "x": is_exec(&m)}),
            ),
            file: Some((canon.clone(), m.len())),
        });
        "f"
    } else {
        items.push(Item {
            header: frame::header_bytes(&json!({"p": "", "k": "d"})),
            file: None,
        });
        let mut stack = vec![(canon.clone(), String::new())];
        while let Some((dir, rel)) = stack.pop() {
            let mut children: Vec<_> = fs::read_dir(&dir)?.flatten().collect();
            children.sort_by_key(|e| e.file_name());
            for c in children {
                let Ok(ft) = c.file_type() else { continue };
                let crel = if rel.is_empty() {
                    c.file_name().to_string_lossy().to_string()
                } else {
                    format!("{rel}/{}", c.file_name().to_string_lossy())
                };
                if ft.is_symlink() {
                    skipped_links += 1;
                    continue;
                }
                if excluded(&ex, &crel) {
                    continue;
                }
                if ft.is_dir() {
                    items.push(Item {
                        header: frame::header_bytes(&json!({"p": crel, "k": "d"})),
                        file: None,
                    });
                    stack.push((c.path(), crel));
                } else if ft.is_file() {
                    let m = c.metadata()?;
                    items.push(Item {
                        header: frame::header_bytes(
                            &json!({"p": crel, "k": "f", "n": m.len(), "x": is_exec(&m)}),
                        ),
                        file: Some((c.path(), m.len())),
                    });
                }
            }
        }
        "d"
    };
    let meta = frame::header_bytes(&json!({"dest": dest, "kind": kind, "name": name}));
    let end = frame::header_bytes(&json!({"end": true}));
    let len = meta.len() as u64
        + end.len() as u64
        + items
            .iter()
            .map(|i| i.header.len() as u64 + i.file.as_ref().map(|f| f.1).unwrap_or(0))
            .sum::<u64>();
    let mut v = client.upload("/v1/fs/put", len, TIMEOUT, |s| {
        s.write_all(&meta)?;
        for it in &items {
            s.write_all(&it.header)?;
            if let Some((p, n)) = &it.file {
                let mut f = File::open(p)?;
                frame::copy_exact(&mut f, s, *n).map_err(|e| {
                    AppError::io(format!(
                        "{} was modified during upload: {}",
                        p.display(),
                        e.message
                    ))
                })?;
            }
        }
        s.write_all(&end)?;
        Ok(())
    })?;
    v["skipped_symlinks"] = json!(skipped_links);
    Ok(v)
}

pub fn get(client: &Client, src: &str, local: &Path, exclude: &[String]) -> Result<Value> {
    let mut br = client.download(
        "/v1/fs/get",
        &json!({"src": src, "exclude": exclude}),
        TIMEOUT,
    )?;
    let meta = frame::read_header(&mut br)?;
    if meta.get("error").is_some() {
        return Err(http::remote_error(&meta, 500));
    }
    let kind = meta["kind"].as_str().unwrap_or_default().to_string();
    let parts = frame::safe_rel(meta["name"].as_str().unwrap_or_default())?;
    if parts.len() != 1 {
        return Err(AppError::bad_request("invalid name returned by peer"));
    }
    let base = if local.is_dir() {
        local.join(&parts[0])
    } else {
        local.to_path_buf()
    };
    if kind == "f" && base.is_dir() {
        return Err(AppError::conflict(format!(
            "local {} is a directory",
            base.display()
        )));
    }
    if kind == "d" && base.is_file() {
        return Err(AppError::conflict(format!(
            "local {} is a file",
            base.display()
        )));
    }
    let (mut files, mut bytes) = (0u64, 0u64);
    loop {
        let h = frame::read_header(&mut br)?;
        if h.get("error").is_some() {
            let mut e = http::remote_error(&h, 500);
            e.message
                .push_str(" (partially downloaded files kept locally)");
            return Err(e);
        }
        if h["end"] == true {
            break;
        }
        let rel = frame::safe_rel(h["p"].as_str().unwrap_or_default())?;
        let target = rel.iter().fold(base.clone(), |p, c| p.join(c));
        match h["k"].as_str() {
            Some("d") => fs::create_dir_all(&target)?,
            Some("f") => {
                let n = h["n"]
                    .as_u64()
                    .ok_or_else(|| AppError::bad_request("file frame missing size"))?;
                let parent = target
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("."));
                fs::create_dir_all(&parent)?;
                let fname = target
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_default();
                let tmp = parent.join(format!(
                    ".{fname}.agent-cli-x-{}.tmp",
                    crate::util::random_hex(4)
                ));
                let written = (|| -> Result<()> {
                    let mut f = File::create(&tmp)?;
                    frame::copy_exact(&mut br, &mut f, n)?;
                    f.sync_all()?;
                    Ok(())
                })();
                if let Err(e) = written {
                    let _ = fs::remove_file(&tmp);
                    return Err(e);
                }
                fs::rename(&tmp, &target).inspect_err(|_| {
                    let _ = fs::remove_file(&tmp);
                })?;
                if h["x"] == true {
                    set_exec(&target);
                }
                files += 1;
                bytes += n;
            }
            _ => return Err(AppError::bad_request("unknown entry type")),
        }
    }
    Ok(json!({"dest": base.to_string_lossy(), "files": files, "bytes": bytes}))
}

/// 对端到对端复制：从 `src` 下载的帧流直接转发给 `dst` 的 put，本机不落盘。
/// 目标端需支持 put_stream（0.0.4 起）；调用方负责事先确认。
pub fn relay(
    src: &Client,
    src_path: &str,
    dst: &Client,
    dest: &str,
    exclude: &[String],
    mut progress: impl FnMut(u64, u64),
) -> Result<Value> {
    let mut br = src.download(
        "/v1/fs/get",
        &json!({"src": src_path, "exclude": exclude}),
        TIMEOUT,
    )?;
    let meta = frame::read_header(&mut br)?;
    if meta.get("error").is_some() {
        return Err(http::remote_error(&meta, 500));
    }
    let kind = meta["kind"].as_str().unwrap_or_default().to_string();
    let name = meta["name"].as_str().unwrap_or_default().to_string();
    if frame::safe_rel(&name)?.len() != 1 {
        return Err(AppError::bad_request("invalid name returned by source"));
    }
    let (mut files, mut bytes) = (0u64, 0u64);
    // source error时记下原因：目标端随后也会因流被截断而报错，两者合并告诉用户
    let mut src_err: Option<AppError> = None;
    let res = dst.upload_frames("/v1/fs/put", TIMEOUT, |s| {
        frame::write_header(s, &json!({"dest": dest, "kind": kind, "name": name}))?;
        loop {
            let h = match frame::read_header(&mut br) {
                Ok(h) => h,
                Err(e) => {
                    src_err = Some(AppError::io(format!("source {}: {}", src.name, e.message)));
                    return Err(AppError::io("source interrupted"));
                }
            };
            if h.get("error").is_some() {
                let mut e = http::remote_error(&h, 500);
                e.message = format!("source {}: {}", src.name, e.message);
                src_err = Some(e);
                return Err(AppError::io("source error"));
            }
            if super::peer_replied(s) {
                return Err(AppError::io("destination ended receiving early"));
            }
            if h["end"] == true {
                frame::write_header(s, &json!({"end": true}))?;
                return Ok(());
            }
            frame::safe_rel(h["p"].as_str().unwrap_or_default())?;
            match h["k"].as_str() {
                Some("d") => frame::write_header(s, &json!({"p": h["p"], "k": "d"}))?,
                Some("f") => {
                    let n = h["n"]
                        .as_u64()
                        .ok_or_else(|| AppError::bad_request("file frame missing size"))?;
                    frame::write_header(
                        s,
                        &json!({"p": h["p"], "k": "f", "n": n, "x": h["x"] == true}),
                    )?;
                    // 逐块转发：区分是源端读不到，还是写往目标端失败
                    let mut left = n;
                    let mut buf = vec![0u8; 256 * 1024];
                    while left > 0 {
                        let want = left.min(buf.len() as u64) as usize;
                        let got = match br.read(&mut buf[..want]) {
                            Ok(0) | Err(_) => {
                                src_err = Some(AppError::io(format!(
                                    "source {} transfer interrupted: {left} bytes of the file missing",
                                    src.name
                                )));
                                return Err(AppError::io("source interrupted"));
                            }
                            Ok(k) => k,
                        };
                        if super::peer_replied(s) {
                            return Err(AppError::io("destination ended receiving early"));
                        }
                        s.write_all(&buf[..got])?;
                        left -= got as u64;
                    }
                    files += 1;
                    bytes += n;
                    progress(files, bytes);
                }
                _ => return Err(AppError::bad_request("unknown entry type")),
            }
        }
    });
    match (res, src_err) {
        (Ok(v), _) => Ok(v),
        (Err(dst_e), Some(mut e)) => {
            e.message
                .push_str(&format!("; destination {}: {}", dst.name, dst_e.message));
            Err(e)
        }
        (Err(e), None) => Err(e),
    }
}

/// sync 列出的变更路径数上限（普通输出与 JSON 相同；总数另给）。
pub const SYNC_LIST: usize = 30;

struct LocalFile {
    rel: String,
    abs: PathBuf,
    size: u64,
}

/// sync 的选项。
pub struct SyncOpts<'a> {
    pub exclude: &'a [String],
    pub delete: bool,
    pub dry_run: bool,
    pub no_ignore: bool,
    /// 方向为对端 → 本地
    pub pull: bool,
    /// 不看同步记录：目标一侧改成与来源一侧相同（推送时本地为准，--pull 时对端为准）
    pub force: bool,
}

struct LocalScan {
    root: PathBuf,
    name: String,
    files: Vec<LocalFile>,
    hashes: Vec<String>,
    ignores: LocalIgnores,
    skipped_links: usize,
}

/// 遍历本地目录（遵守 .gitignore，`no_ignore` 关闭；总是跳过 .git 与符号链接）并计算 sha256。
/// `--pull` 时本地目录可以不存在：dry run 当作空目录，否则先创建。
fn scan_local(local: &Path, o: &SyncOpts) -> Result<LocalScan> {
    if o.pull && !local.exists() {
        if o.dry_run {
            let root = std::path::absolute(local)?;
            let name = root
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "root".into());
            return Ok(LocalScan {
                root,
                name,
                files: Vec::new(),
                hashes: Vec::new(),
                ignores: LocalIgnores::default(),
                skipped_links: 0,
            });
        }
        fs::create_dir_all(local)?;
    }
    let root = dunce::canonicalize(local)
        .map_err(|e| AppError::not_found(format!("invalid local path {}: {e}", local.display())))?;
    if !root.is_dir() {
        return Err(AppError::bad_request(format!(
            "{} is not a directory; use put/get for a single file",
            local.display()
        )));
    }
    let name = root
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "root".into());
    let ex = exclude_set(o.exclude)?;
    let no_ignore = o.no_ignore;
    let mut skipped_links = 0usize;
    let mut files = Vec::new();
    let mut ignores = LocalIgnores::default();
    if !no_ignore {
        ignores.add_parents(&root);
    }
    let walker = ignore::WalkBuilder::new(&root)
        .hidden(false)
        .git_ignore(!no_ignore)
        .git_exclude(!no_ignore)
        .git_global(false)
        .ignore(!no_ignore)
        .require_git(false)
        .parents(!no_ignore)
        .sort_by_file_name(|a, b| a.cmp(b))
        .filter_entry(|e| e.file_name() != ".git")
        .build();
    for item in walker {
        let item = item.map_err(|e| AppError::io(e.to_string()))?;
        let Some(ft) = item.file_type() else { continue };
        let rel = item
            .path()
            .strip_prefix(&root)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if rel.is_empty() || excluded(&ex, &rel) {
            continue;
        }
        if ft.is_symlink() {
            skipped_links += 1;
        } else if ft.is_file() {
            if !no_ignore && matches!(item.file_name().to_str(), Some(".gitignore" | ".ignore")) {
                ignores.add(item.path());
            }
            let size = item.metadata().map(|m| m.len()).unwrap_or(0);
            files.push(LocalFile {
                rel,
                abs: item.path().to_path_buf(),
                size,
            });
        }
    }
    let hashes = hash_all(&files)?;
    Ok(LocalScan {
        root,
        name,
        files,
        hashes,
        ignores,
        skipped_links,
    })
}

/// 上次同步后两侧一致的内容（路径 → sha256），按 对端名 + 远端目录 + 本地目录 保存在
/// `~/.agent-cli-x/sync/`，用于三方比对：只传真正改过的一侧，两侧都改了才算冲突。
type SyncBase = std::collections::BTreeMap<String, String>;

fn state_path(peer: &str, dest: &str, root: &Path) -> PathBuf {
    let key = format!("{peer}\n{dest}\n{}", root.display());
    crate::config::home_dir().join("sync").join(format!(
        "{}.json",
        &crate::util::sha256_hex(key.as_bytes())[..16]
    ))
}

fn load_state(path: &Path) -> Option<SyncBase> {
    let v: Value = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    serde_json::from_value(v.get("files")?.clone()).ok()
}

fn save_state(path: &Path, peer: &str, dest: &str, root: &Path, files: &SyncBase) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let v = json!({"peer": peer, "dest": dest, "local": root.to_string_lossy(), "files": files});
    let _ = crate::util::atomic_write(path, v.to_string().as_bytes());
}

#[derive(Debug, PartialEq)]
enum Act {
    Same,
    /// 来源一侧的内容写到目标一侧
    Send,
    /// 来源一侧已删除，目标一侧跟着删
    Delete,
    /// 只有目标一侧改过：保持原样，下次反方向同步时带回
    Ahead,
    Conflict(&'static str),
}

/// 三方比对。`src` 为这次同步的来源（推送时是本地，`--pull` 时是对端），`dst` 为目标；
/// None = 该侧没有此文件，"~" = 存在但内容不同（未算哈希）。`base`：None = 没有同步记录，
/// Some(x) = 上次同步时的内容（x 为 None 表示那时没有此文件）。
fn decide(src: Option<&str>, dst: Option<&str>, base: Option<Option<&str>>, pull: bool) -> Act {
    if src == dst {
        return Act::Same;
    }
    let Some(b) = base else {
        return if src.is_some() {
            Act::Send
        } else {
            Act::Delete
        };
    };
    match (src != b, dst != b) {
        (false, _) => Act::Ahead,
        (true, false) if src.is_some() => Act::Send,
        (true, false) => Act::Delete,
        (true, true) => Act::Conflict(match (src.is_none(), dst.is_none(), b.is_none(), pull) {
            (true, _, _, false) => "deleted here, changed on the peer",
            (true, _, _, true) => "deleted on the peer, changed here",
            (_, true, _, false) => "changed here, deleted on the peer",
            (_, true, _, true) => "changed on the peer, deleted here",
            (_, _, true, _) => "created on both sides",
            _ => "changed on both sides",
        }),
    }
}

/// 一个待比对的文件。
struct Cand<'a> {
    rel: String,
    src: Option<&'a str>,
    dst: Option<&'a str>,
    size: u64,
    /// 推送时对应的本地文件
    local: Option<usize>,
    /// 推送 --delete 时对端是否允许删除
    deletable: bool,
}

/// 目录同步。默认把本地目录推到对端（只传新增或变化的文件），`pull` 时反过来把对端的改动取回本地。
/// 记录上次同步的内容做三方比对：只有一侧改过的文件按改动方向同步，另一侧改过的保持不动并提示，
/// 两侧都改过的是冲突，整次同步不做任何修改（`force` 时不看记录，以来源一侧为准）。
/// `delete` 时删除目标一侧多出的文件（推送：对端删除前备份，可 rollback；取回：本地删除前备份）。
pub fn sync(client: &Client, local: &Path, dest: &str, o: &SyncOpts) -> Result<Value> {
    let scan = scan_local(local, o)?;
    let state_file = state_path(&client.name, dest, &scan.root);
    let base = load_state(&state_file);
    let manifest: Vec<Value> = scan
        .files
        .iter()
        .zip(&scan.hashes)
        .map(|(f, h)| json!([f.rel, f.size, h]))
        .collect();
    let plan = client.call(
        "/v1/fs/sync",
        &json!({"dest": dest, "files": manifest, "delete": o.delete, "exclude": o.exclude,
                "v": 2, "pull": o.pull, "known": base.is_some()}),
        TIMEOUT,
    )?;
    if plan["v"] != 2 {
        if o.pull {
            return Err(AppError::new(
                "unsupported",
                format!(
                    "peer {} is too old for sync --pull; run `agent-cli-x upgrade {}` first",
                    client.name, client.name
                ),
            ));
        }
        let mut v = legacy_push(client, &scan, dest, o, &plan)?;
        v["old_peer"] = json!(true);
        return Ok(v);
    }
    let none = Vec::new();
    let remote = plan["remote"].as_array().unwrap_or(&none);
    let extra = plan["extra"].as_array().unwrap_or(&none);
    if remote.len() != scan.files.len() {
        return Err(AppError::bad_request(
            "peer returned a sync state of the wrong length",
        ));
    }
    let b = |rel: &str| base.as_ref().map(|m| m.get(rel).map(String::as_str));
    let mut denied = Vec::new();
    let mut cands = Vec::new();
    let mut new_base = SyncBase::new();
    let keep = |rel: &str, nb: &mut SyncBase| {
        if let Some(Some(x)) = b(rel) {
            nb.insert(rel.to_string(), x.to_string());
        }
    };
    let mut ahead = Vec::new();
    for (i, (f, r)) in scan.files.iter().zip(remote).enumerate() {
        if r == "!" {
            denied.push(f.rel.clone());
            keep(&f.rel, &mut new_base);
            continue;
        }
        let (l, r) = (Some(scan.hashes[i].as_str()), r.as_str());
        let (src, dst) = if o.pull { (r, l) } else { (l, r) };
        cands.push(Cand {
            rel: f.rel.clone(),
            src,
            dst,
            size: f.size,
            local: Some(i),
            deletable: true,
        });
    }
    for e in extra {
        let rel = e[0].as_str().unwrap_or_default().to_string();
        if rel.is_empty() || scan.ignores.ignored(&scan.root, &rel) {
            continue;
        }
        let h = e[2].as_str();
        if !o.pull && !o.delete {
            // 不删除时只关心对端新建的文件（对端未算哈希）
            if !o.force && b(&rel) == Some(None) {
                ahead.push(rel);
            } else {
                keep(&rel, &mut new_base);
            }
            continue;
        }
        let (src, dst) = if o.pull { (h, None) } else { (None, h) };
        cands.push(Cand {
            rel,
            src,
            dst,
            size: e[1].as_u64().unwrap_or(0),
            local: None,
            deletable: e[3] == true,
        });
    }
    let mut send = Vec::new();
    let mut deletes = Vec::new();
    let mut conflicts = Vec::new();
    let (mut same, mut delete_denied) = (0u64, 0u64);
    for c in cands {
        // --force 不看同步记录：目标一侧变成与来源一侧相同（另一侧的改动与冲突都被覆盖）
        let base = if o.force { None } else { b(&c.rel) };
        match decide(c.src, c.dst, base, o.pull) {
            Act::Same => {
                same += 1;
                if let Some(h) = c.src {
                    new_base.insert(c.rel, h.to_string());
                }
            }
            Act::Send => {
                // 推送：本地哈希即结果；取回：下载时再记
                if !o.pull {
                    if let Some(h) = c.src {
                        new_base.insert(c.rel.clone(), h.to_string());
                    }
                }
                send.push(c);
            }
            Act::Delete if !o.delete => keep(&c.rel, &mut new_base),
            Act::Delete if !c.deletable => {
                delete_denied += 1;
                keep(&c.rel, &mut new_base);
            }
            Act::Delete => deletes.push(c.rel),
            Act::Ahead => {
                keep(&c.rel, &mut new_base);
                ahead.push(c.rel);
            }
            Act::Conflict(why) => {
                keep(&c.rel, &mut new_base);
                conflicts.push(format!("{} ({why})", c.rel));
            }
        }
    }
    let bytes: u64 = send.iter().map(|c| c.size).sum();
    let mut changed: Vec<String> = send.iter().map(|c| format!("+ {}", c.rel)).collect();
    changed.extend(deletes.iter().map(|p| format!("- {p}")));
    let omitted = changed.len().saturating_sub(SYNC_LIST);
    changed.truncate(SYNC_LIST);
    let mut v = json!({
        "dest": plan["dest"],
        "bytes": bytes,
        "deleted": deletes.len(),
        "unchanged": same,
        "changed": changed,
        "changed_omitted": omitted,
        "dry_run": o.dry_run,
    });
    v[if o.pull { "downloaded" } else { "uploaded" }] = json!(send.len());
    if o.pull {
        v["pull"] = json!(true);
        v["local"] = json!(scan.root.to_string_lossy());
    }
    let list = |v: &mut Value, key: &str, items: &[String], limit: usize| {
        if !items.is_empty() {
            v[key] = json!(&items[..items.len().min(limit)]);
            v[format!("{key}_count")] = json!(items.len());
        }
    };
    list(&mut v, "conflicts", &conflicts, SYNC_LIST);
    list(&mut v, "ahead", &ahead, SYNC_AHEAD_LIST);
    list(&mut v, "denied", &denied, SYNC_AHEAD_LIST);
    if delete_denied > 0 {
        v["delete_denied"] = json!(delete_denied);
    }
    if scan.skipped_links > 0 {
        v["skipped_symlinks"] = json!(scan.skipped_links);
    }
    if !conflicts.is_empty() && !o.dry_run {
        let mut msg = format!(
            "{} files changed on both sides since the last sync; nothing was changed:\n  {}",
            conflicts.len(),
            conflicts[..conflicts.len().min(SYNC_LIST)].join("\n  ")
        );
        if conflicts.len() > SYNC_LIST {
            msg.push_str(&format!("\n  ... {} more", conflicts.len() - SYNC_LIST));
        }
        let (winner, hint) = if o.pull {
            (
                "the peer",
                "keep the local versions by syncing without --pull and --force",
            )
        } else {
            (
                "this machine",
                "take the peer's versions with --pull --force",
            )
        };
        msg.push_str(&format!(
            "\nMerge them by hand, then rerun with --force to let {winner} win (or {hint})"
        ));
        return Err(AppError::conflict(msg));
    }
    if o.dry_run {
        return Ok(v);
    }
    if !send.is_empty() || !deletes.is_empty() {
        if o.pull {
            let names: Vec<&str> = send.iter().map(|c| c.rel.as_str()).collect();
            let r = pull_files(client, dest, &scan.root, o.exclude, &names, &deletes)?;
            v["bytes"] = json!(r.bytes);
            v["downloaded"] = json!(r.written.len());
            if let Some(dir) = r.backup {
                v["backup"] = json!(dir.to_string_lossy());
            }
            new_base.extend(r.written);
        } else {
            let upload: Vec<&LocalFile> = send
                .iter()
                .filter_map(|c| c.local.map(|i| &scan.files[i]))
                .collect();
            let r = push_frames(client, dest, &scan.name, &upload, &deletes)?;
            v["bytes"] = r["bytes"].clone();
            if r.get("deleted").is_some() {
                v["deleted"] = r["deleted"].clone();
            }
            v["op_id"] = r["op_id"].clone();
            if r["can_rollback"] == false {
                v["can_rollback"] = json!(false);
            }
        }
    }
    save_state(&state_file, &client.name, dest, &scan.root, &new_base);
    Ok(v)
}

/// 对端不支持 sync v2（0.0.23）：沿用它给出的上传 / 删除计划，没有冲突检测。
fn legacy_push(
    client: &Client,
    scan: &LocalScan,
    dest: &str,
    o: &SyncOpts,
    plan: &Value,
) -> Result<Value> {
    let upload: Vec<&LocalFile> = plan["upload"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| scan.files.get(i.as_u64()? as usize))
        .collect();
    // 对端按它自己的 .gitignore 挑出多余文件；本地规则忽略的（例如这次才加进 .gitignore 的构建目录）也保留
    let deletes: Vec<String> = plan["delete"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|p| p.as_str().map(str::to_string))
        .filter(|p| !scan.ignores.ignored(&scan.root, p))
        .collect();
    let bytes: u64 = upload.iter().map(|f| f.size).sum();
    let mut changed: Vec<String> = upload.iter().map(|f| format!("+ {}", f.rel)).collect();
    changed.extend(deletes.iter().map(|p| format!("- {p}")));
    let omitted = changed.len().saturating_sub(SYNC_LIST);
    changed.truncate(SYNC_LIST);
    let mut v = json!({
        "dest": plan["dest"],
        "uploaded": upload.len(),
        "bytes": bytes,
        "deleted": deletes.len(),
        "unchanged": plan["unchanged"],
        "changed": changed,
        "changed_omitted": omitted,
        "dry_run": o.dry_run,
    });
    if plan["denied_count"].as_u64().is_some_and(|n| n > 0) {
        v["denied"] = plan["denied"].clone();
        v["denied_count"] = plan["denied_count"].clone();
    }
    if plan["delete_denied"].as_u64().is_some_and(|n| n > 0) {
        v["delete_denied"] = plan["delete_denied"].clone();
    }
    if scan.skipped_links > 0 {
        v["skipped_symlinks"] = json!(scan.skipped_links);
    }
    if o.dry_run || (upload.is_empty() && deletes.is_empty()) {
        return Ok(v);
    }
    let r = push_frames(client, dest, &scan.name, &upload, &deletes)?;
    v["bytes"] = r["bytes"].clone();
    if r.get("deleted").is_some() {
        v["deleted"] = r["deleted"].clone();
    }
    v["op_id"] = r["op_id"].clone();
    if r["can_rollback"] == false {
        v["can_rollback"] = json!(false);
    }
    Ok(v)
}

/// 一次 put 请求上传文件并删除多余文件（对端在同一个操作里备份，一次 rollback 全部撤销）。
fn push_frames(
    client: &Client,
    dest: &str,
    name: &str,
    upload: &[&LocalFile],
    deletes: &[String],
) -> Result<Value> {
    let meta = frame::header_bytes(&json!({"dest": dest, "kind": "d", "name": name, "into": true}));
    let root_dir = frame::header_bytes(&json!({"p": "", "k": "d"}));
    let end = frame::header_bytes(&json!({"end": true}));
    let mut items = Vec::new();
    for f in upload {
        let m = fs::metadata(&f.abs)?;
        items.push(Item {
            header: frame::header_bytes(
                &json!({"p": f.rel, "k": "f", "n": m.len(), "x": is_exec(&m)}),
            ),
            file: Some((f.abs.clone(), m.len())),
        });
    }
    for p in deletes {
        items.push(Item {
            header: frame::header_bytes(&json!({"p": p, "k": "rm"})),
            file: None,
        });
    }
    let len = (meta.len() + root_dir.len() + end.len()) as u64
        + items
            .iter()
            .map(|i| i.header.len() as u64 + i.file.as_ref().map(|f| f.1).unwrap_or(0))
            .sum::<u64>();
    client.upload("/v1/fs/put", len, TIMEOUT, |s| {
        s.write_all(&meta)?;
        s.write_all(&root_dir)?;
        for it in &items {
            s.write_all(&it.header)?;
            if let Some((p, n)) = &it.file {
                let mut f = File::open(p)?;
                frame::copy_exact(&mut f, s, *n).map_err(|e| {
                    AppError::io(format!(
                        "{} was modified during upload: {}",
                        p.display(),
                        e.message
                    ))
                })?;
            }
        }
        s.write_all(&end)?;
        Ok(())
    })
}

/// 取回结果。
struct Pulled {
    bytes: u64,
    /// 写入的文件及其内容的 sha256
    written: SyncBase,
    /// 被覆盖或删除的本地文件的备份目录
    backup: Option<PathBuf>,
}

/// 写入时顺带计算 sha256。
struct HashWriter<W> {
    inner: W,
    ctx: ring::digest::Context,
}

impl<W: Write> Write for HashWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.ctx.update(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// 下载对端的指定文件到本地目录并删除 `deletes`；被覆盖或删除的本地文件先备份到
/// `~/.agent-cli-x/sync-backup/<时间>/`（保留 7 天）。
fn pull_files(
    client: &Client,
    src: &str,
    root: &Path,
    exclude: &[String],
    names: &[&str],
    deletes: &[String],
) -> Result<Pulled> {
    let backups = crate::config::home_dir().join("sync-backup");
    crate::util::prune_older_than(&backups, 7);
    let backup_dir = backups.join(format!(
        "{}-{}",
        crate::util::compact_ts(),
        crate::util::random_hex(2)
    ));
    let mut backed_up = false;
    let mut backup = |target: &Path, rel: &[String]| -> Result<()> {
        if !target.is_file() {
            return Ok(());
        }
        let to = rel.iter().fold(backup_dir.clone(), |p, c| p.join(c));
        if let Some(parent) = to.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(target, &to)?;
        backed_up = true;
        Ok(())
    };
    let mut out = Pulled {
        bytes: 0,
        written: SyncBase::new(),
        backup: None,
    };
    if !names.is_empty() {
        let mut br = client.download(
            "/v1/fs/get",
            &json!({"src": src, "files": names, "exclude": exclude}),
            TIMEOUT,
        )?;
        let meta = frame::read_header(&mut br)?;
        if meta.get("error").is_some() {
            return Err(http::remote_error(&meta, 500));
        }
        loop {
            let h = frame::read_header(&mut br)?;
            if h.get("error").is_some() {
                let mut e = http::remote_error(&h, 500);
                e.message.push_str(" (files already written were kept)");
                return Err(e);
            }
            if h["end"] == true {
                break;
            }
            let rel = frame::safe_rel(h["p"].as_str().unwrap_or_default())?;
            if h["k"] != "f" || rel.is_empty() {
                continue;
            }
            let n = h["n"]
                .as_u64()
                .ok_or_else(|| AppError::bad_request("file frame missing size"))?;
            let target = rel.iter().fold(root.to_path_buf(), |p, c| p.join(c));
            let parent = target.parent().unwrap_or(root).to_path_buf();
            fs::create_dir_all(&parent)?;
            backup(&target, &rel)?;
            let tmp = parent.join(format!(
                ".{}.agent-cli-x-{}.tmp",
                rel.last().map(String::as_str).unwrap_or("f"),
                crate::util::random_hex(4)
            ));
            let written = (|| -> Result<String> {
                let mut w = HashWriter {
                    inner: File::create(&tmp)?,
                    ctx: ring::digest::Context::new(&ring::digest::SHA256),
                };
                frame::copy_exact(&mut br, &mut w, n)?;
                w.inner.sync_all()?;
                Ok(crate::util::hex(w.ctx.finish().as_ref()))
            })();
            let sha = match written {
                Ok(s) => s,
                Err(e) => {
                    let _ = fs::remove_file(&tmp);
                    return Err(e);
                }
            };
            fs::rename(&tmp, &target).inspect_err(|_| {
                let _ = fs::remove_file(&tmp);
            })?;
            if h["x"] == true {
                set_exec(&target);
            }
            out.bytes += n;
            out.written.insert(rel.join("/"), sha);
        }
    }
    for p in deletes {
        let rel = frame::safe_rel(p)?;
        let target = rel.iter().fold(root.to_path_buf(), |a, c| a.join(c));
        backup(&target, &rel)?;
        if target.is_file() {
            fs::remove_file(&target)?;
        }
    }
    if backed_up {
        out.backup = Some(backup_dir);
    }
    Ok(out)
}

/// sync 输出里无冲突时提示的路径数上限（另一侧较新、无权限的文件；总数另给）。
const SYNC_AHEAD_LIST: usize = 10;

/// 本地 .gitignore / .ignore 规则：判断对端多出的文件按本地规则是否本就不该同步。
#[derive(Default)]
struct LocalIgnores {
    /// (规则文件所在目录, 规则)，按目录深度从深到浅排列（深层规则优先）
    rules: Vec<(PathBuf, ignore::gitignore::Gitignore)>,
}

impl LocalIgnores {
    fn add(&mut self, file: &Path) {
        let Some(dir) = file.parent() else { return };
        let mut b = ignore::gitignore::GitignoreBuilder::new(dir);
        if b.add(file).is_none() {
            if let Ok(g) = b.build() {
                self.rules.push((dir.to_path_buf(), g));
                self.rules
                    .sort_by_key(|(d, _)| std::cmp::Reverse(d.components().count()));
            }
        }
    }

    /// 同步根目录上层的 .gitignore（到仓库根为止），与遍历时的 `parents(true)` 一致。
    fn add_parents(&mut self, root: &Path) {
        let mut dir = root.parent();
        while let Some(d) = dir {
            let f = d.join(".gitignore");
            if f.is_file() {
                self.add(&f);
            }
            if d.join(".git").exists() {
                break;
            }
            dir = d.parent();
        }
    }

    fn ignored(&self, root: &Path, rel: &str) -> bool {
        let abs = rel.split('/').fold(root.to_path_buf(), |p, c| p.join(c));
        for (dir, g) in &self.rules {
            if !abs.starts_with(dir) {
                continue;
            }
            match g.matched_path_or_any_parents(&abs, false) {
                ignore::Match::Ignore(_) => return true,
                ignore::Match::Whitelist(_) => return false,
                ignore::Match::None => {}
            }
        }
        false
    }
}

/// 并行计算本地文件的 sha256（按 CPU 数分块）。
fn hash_all(files: &[LocalFile]) -> Result<Vec<String>> {
    let threads = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(1, 8);
    let chunk = files.len().div_ceil(threads).max(1);
    std::thread::scope(|s| {
        let handles: Vec<_> = files
            .chunks(chunk)
            .map(|part| {
                s.spawn(move || {
                    part.iter()
                        .map(|f| {
                            crate::util::sha256_file(&f.abs).map_err(|e| {
                                AppError::io(format!("cannot read {}: {e}", f.abs.display()))
                            })
                        })
                        .collect::<Result<Vec<_>>>()
                })
            })
            .collect();
        let mut out = Vec::with_capacity(files.len());
        for h in handles {
            out.extend(
                h.join()
                    .map_err(|_| AppError::internal("hash thread panicked"))??,
            );
        }
        Ok(out)
    })
}

#[cfg(test)]
mod sync_tests {
    use super::*;

    #[test]
    fn three_way_decisions() {
        let (a, b, c) = (Some("a"), Some("b"), Some("c"));
        // 没有记录：来源为准
        assert_eq!(decide(a, b, None, false), Act::Send);
        assert_eq!(decide(None, b, None, false), Act::Delete);
        assert_eq!(decide(a, a, None, false), Act::Same);
        assert_eq!(decide(a, Some("~"), None, false), Act::Send);
        // 只有来源改过
        assert_eq!(decide(b, a, Some(a), false), Act::Send);
        assert_eq!(decide(a, None, Some(None), false), Act::Send);
        assert_eq!(decide(None, a, Some(a), false), Act::Delete);
        // 只有目标改过：不动
        assert_eq!(decide(a, b, Some(a), false), Act::Ahead);
        assert_eq!(decide(a, None, Some(a), false), Act::Ahead);
        assert_eq!(decide(None, b, Some(None), false), Act::Ahead);
        // 两侧都改过
        assert_eq!(
            decide(b, c, Some(a), false),
            Act::Conflict("changed on both sides")
        );
        assert_eq!(
            decide(b, c, Some(None), true),
            Act::Conflict("created on both sides")
        );
        assert_eq!(
            decide(b, None, Some(a), false),
            Act::Conflict("changed here, deleted on the peer")
        );
        assert_eq!(
            decide(b, None, Some(a), true),
            Act::Conflict("changed on the peer, deleted here")
        );
        assert_eq!(
            decide(None, b, Some(a), true),
            Act::Conflict("deleted on the peer, changed here")
        );
    }

    #[test]
    fn state_path_depends_on_peer_dest_and_local_dir() {
        let a = state_path("b", "proj:web", Path::new("/x/web"));
        assert_eq!(a, state_path("b", "proj:web", Path::new("/x/web")));
        assert_ne!(a, state_path("c", "proj:web", Path::new("/x/web")));
        assert_ne!(a, state_path("b", "proj:app", Path::new("/x/web")));
        assert_ne!(a, state_path("b", "proj:web", Path::new("/y/web")));
    }
}
