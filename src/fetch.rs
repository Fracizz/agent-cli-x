//! HTTP(S) artifact download. Both paths use the peer's network policy.
//! A resumed request never appends a 200 response to an existing prefix.
mod origin;

use crate::client::Client;
use crate::error::{AppError, Result};
use crate::{frame, platform, util};
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs::{self, File};
use std::io::{BufRead, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const STALL: Duration = Duration::from_secs(30);
const DEADLINE: Duration = Duration::from_secs(30 * 60);

#[derive(Clone, Copy, clap::ValueEnum, PartialEq)]
pub enum Via {
    Auto,
    Proxy,
    Peer,
}

#[derive(Serialize, Deserialize)]
pub struct Request {
    url: String,
    offset: u64,
    etag: Option<String>,
}

struct Response {
    body: Box<dyn BufRead>,
    chunked: bool,
    len: Option<u64>,
    start: u64,
    etag: Option<String>,
    sha256: Option<String>,
    incomplete: bool,
}

fn network(e: std::io::Error) -> AppError {
    use std::io::ErrorKind::*;
    match e.kind() {
        TimedOut | WouldBlock => AppError::new("timeout", "download stalled"),
        InvalidData => AppError::denied(format!("invalid TLS data: {e}")),
        _ => AppError::connect(format!("download interrupted: {e}")),
    }
}

fn chunk_line(r: &mut dyn BufRead) -> Result<String> {
    let mut s = String::new();
    r.take(1024).read_line(&mut s).map_err(network)?;
    if !s.ends_with("\r\n") {
        return Err(AppError::connect("incomplete chunk header"));
    }
    s.truncate(s.len() - 2);
    Ok(s)
}

impl Response {
    // Return a digest of the received range. An optional second digest covers
    // the pre-existing prefix plus the new range for local disk verification.
    fn copy(
        &mut self,
        file: &mut File,
        max: u64,
        mut whole: Option<&mut Context>,
    ) -> Result<(u64, String)> {
        let too_big =
            || AppError::bad_request("peer download exceeds max_transfer_mb; use --via proxy");
        if self.len.is_some_and(|n| n > max) {
            return Err(too_big());
        }
        let mut hash = Context::new(&SHA256);
        let mut buf = vec![0; 65536];
        let mut received = 0u64;
        let mut left = if self.chunked {
            0
        } else {
            self.len.unwrap_or(u64::MAX)
        };
        let started = Instant::now();
        loop {
            if started.elapsed() > DEADLINE {
                return Err(AppError::new("timeout", "download exceeded 30 minutes"));
            }
            if left == 0 {
                if !self.chunked {
                    break;
                }
                let s = chunk_line(&mut *self.body)?;
                left = u64::from_str_radix(s.split(';').next().unwrap_or("").trim(), 16)
                    .map_err(|_| AppError::bad_request("invalid HTTP chunk size"))?;
                if left == 0 {
                    for i in 0..64 {
                        if chunk_line(&mut *self.body)?.is_empty() {
                            break;
                        }
                        if i == 63 {
                            return Err(AppError::bad_request("too many HTTP trailers"));
                        }
                    }
                    break;
                }
                if left > max - received {
                    return Err(too_big());
                }
            }
            let room = left.min(buf.len() as u64) as usize;
            let n = self.body.read(&mut buf[..room]).map_err(network)?;
            if n == 0 {
                if self.chunked || self.len.is_some() {
                    return Err(AppError::connect(
                        "origin closed before the file was complete",
                    ));
                }
                break;
            }
            received += n as u64;
            if received > max {
                return Err(too_big());
            }
            file.write_all(&buf[..n])?;
            hash.update(&buf[..n]);
            if let Some(ref mut ctx) = whole {
                ctx.update(&buf[..n]);
            }
            left -= n as u64;
            if left == 0 && self.chunked && !chunk_line(&mut *self.body)?.is_empty() {
                return Err(AppError::bad_request("malformed chunk boundary"));
            }
        }
        if self.len.is_some_and(|n| n != received) {
            return Err(AppError::connect("incomplete response body"));
        }
        let digest = util::hex(hash.finish().as_ref());
        if self
            .sha256
            .as_ref()
            .is_some_and(|expected| expected != &digest)
        {
            return Err(AppError::io("SHA-256 mismatch in transfer from peer"));
        }
        if self.incomplete {
            return Err(AppError::connect("peer received only part of the file"));
        }
        Ok((received, digest))
    }
}

pub fn spool<S: Read + Write + 'static>(
    req: &Request,
    dial: impl FnMut(&str, u16) -> Result<S>,
    file: &mut File,
    max: u64,
) -> Result<serde_json::Value> {
    let mut response = origin::get(req, dial)?;
    // If the origin drops mid-download, send the validated prefix back
    // before dropping the temporary file. Only the caller owns retry state.
    let (n, digest, incomplete) = match response.copy(file, max, None) {
        Ok((n, digest)) => (n, digest, false),
        Err(e)
            if matches!(e.code.as_str(), "connect" | "timeout") && file.metadata()?.len() > 0 =>
        {
            (
                file.metadata()?.len(),
                util::hex(hash_prefix(file)?.finish().as_ref()),
                true,
            )
        }
        Err(e) => return Err(e),
    };
    file.rewind()?;
    Ok(
        json!({"n":n,"sha256":digest,"start":response.start,"etag":response.etag,"incomplete":incomplete}),
    )
}

fn open(client: &Client, req: &Request, remote: bool) -> Result<Response> {
    if !remote {
        return origin::get(req, |host, port| {
            let tunnel =
                client.download("/v1/connect", &json!({"host":host,"port":port}), STALL)?;
            if !tunnel.buffer().is_empty() {
                return Err(AppError::connect("unexpected data before HTTP request"));
            }
            Ok(tunnel.into_inner())
        });
    }
    let mut body = client
        .download("/v1/fetch", &json!(req), DEADLINE + Duration::from_secs(90))
        .map_err(|e| {
            if e.code == "not_found" && e.message.contains("unknown endpoint") {
                AppError::new(
                    "unsupported",
                    format!(
                        "peer lacks fetch endpoint; use --via proxy or agent-cli-x upgrade {}",
                        client.name
                    ),
                )
            } else {
                e
            }
        })?;
    body.get_mut().sock.set_read_timeout(Some(STALL))?;
    let frame = frame::read_header(&mut body)
        .map_err(|_| AppError::connect("missing peer download header"))?;
    let invalid = || AppError::io("invalid peer download header");
    let start = frame["start"].as_u64().ok_or_else(invalid)?;
    if start != 0 && start != req.offset {
        return Err(invalid());
    }
    Ok(Response {
        start,
        len: Some(frame["n"].as_u64().ok_or_else(invalid)?),
        sha256: Some(frame["sha256"].as_str().ok_or_else(invalid)?.into()),
        etag: frame["etag"]
            .as_str()
            .filter(|v| origin::strong(v))
            .map(str::to_owned),
        incomplete: frame["incomplete"].as_bool().ok_or_else(invalid)?,
        body: Box::new(body),
        chunked: false,
    })
}

fn hash_prefix(file: &mut File) -> Result<Context> {
    file.rewind()?;
    Ok(util::sha256_reader(file)?)
}

// Sibling staging keeps publication on the same filesystem. The URL (often
// signed) is never stored in the marker or included in a failure message.
struct Partial {
    dir: PathBuf,
    key: String,
    file: File,
    etag: Option<String>,
}

impl Partial {
    fn new(out: &Path, url: &str) -> Result<Self> {
        let parent = out
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let name = out
            .file_name()
            .ok_or_else(|| AppError::bad_request("--out must name a file"))?;
        fs::create_dir_all(parent)?;
        let key = util::sha256_hex(format!("{}\0{url}", name.to_string_lossy()).as_bytes());
        let dir = parent.join(format!(".acx-fetch-{}", &key[..24]));
        let data = dir.join("data");
        let marker = dir.join("state");
        let builder = &mut fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        let created = match builder.create(&dir) {
            Ok(()) => true,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => false,
            Err(e) => return Err(e.into()),
        };
        let invalid = || AppError::conflict("invalid download staging path; choose another --out");
        let file = if created {
            File::create_new(&data)?
        } else {
            if !dir.symlink_metadata()?.is_dir()
                || !data.symlink_metadata()?.is_file()
                || !marker.symlink_metadata()?.is_file()
                || marker.metadata()?.len() > 1024
            {
                return Err(invalid());
            }
            File::options().read(true).write(true).open(&data)?
        };
        if !platform::lock_exclusive(&file, false)? {
            return Err(AppError::new("busy", "another fetch is writing this file"));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if file.metadata()?.nlink() != 1 {
                return Err(invalid());
            }
        }
        let etag = if created {
            util::atomic_write(&marker, key.as_bytes())?;
            None
        } else {
            let state = fs::read_to_string(&marker)?;
            let tag = state.strip_prefix(&key).ok_or_else(invalid)?;
            origin::strong(tag).then(|| tag.to_owned())
        };
        Ok(Self {
            dir,
            key,
            file,
            etag,
        })
    }

    fn cleanup(self) {
        drop(self.file);
        let _ = fs::remove_file(self.dir.join("data"));
        let _ = fs::remove_file(self.dir.join("state"));
        let _ = fs::remove_dir(self.dir);
    }

    fn receive(
        &mut self,
        mut response: Response,
        expected: Option<&str>,
    ) -> Result<(u64, String, u64)> {
        let start = response.start;
        if start == 0 {
            self.file.set_len(0)?;
            self.etag = response.etag.take();
            let marker = self.dir.join("state");
            let state = format!("{}{}", self.key, self.etag.as_deref().unwrap_or_default());
            util::atomic_write(&marker, state.as_bytes())?;
        }
        if self.file.metadata()?.len() != start {
            return Err(AppError::conflict("partial file length changed"));
        }
        let mut hash = hash_prefix(&mut self.file)?;
        let (n, _) = response.copy(&mut self.file, u64::MAX, Some(&mut hash))?;
        self.file.sync_all()?;
        let digest = util::hex(hash.finish().as_ref());
        let saved = util::hex(hash_prefix(&mut self.file)?.finish().as_ref());
        if saved != digest || self.file.metadata()?.len() != start + n {
            return Err(AppError::io("local SHA-256 verification failed"));
        }
        if expected.is_some_and(|s| s != digest) {
            return Err(AppError::conflict(format!(
                "SHA-256 mismatch (got {digest}); check --sha256"
            )));
        }
        Ok((start + n, digest, start))
    }
}

pub fn run(
    client: &Client,
    url: String,
    out: &Path,
    sha256: Option<String>,
    via: Via,
    retries: u8,
    json_output: bool,
) -> Result<i32> {
    // URL fragments have no role in the request and can contain private data.
    let mut url = url;
    if let Some(n) = url.find('#') {
        url.truncate(n);
    }
    origin::validate(&url)?;
    let expected = sha256.map(|s| s.to_ascii_lowercase());
    if expected
        .as_ref()
        .is_some_and(|v| v.len() != 64 || !v.bytes().all(|b| b.is_ascii_hexdigit()))
    {
        return Err(AppError::bad_request(
            "--sha256 requires 64 hexadecimal digits",
        ));
    }
    if out.try_exists()? {
        return Err(AppError::conflict(
            "output already exists; choose a different --out",
        ));
    }
    let mut partial = Partial::new(out, &url)?;
    let mut remote = via == Via::Peer;
    let mut switched = false;
    let mut attempts = 0;
    let mut remaining = retries;
    let mut restarted = false;
    let mut last_proxy = None;
    let result = loop {
        attempts += 1;
        let offset = if partial.etag.is_some() || expected.is_some() {
            partial.file.metadata()?.len()
        } else {
            0
        };
        let req = Request {
            url: url.clone(),
            offset,
            etag: partial.etag.clone(),
        };
        let response = open(client, &req, remote);
        let no_connection = response.as_ref().is_err_and(|e| {
            matches!(e.code.as_str(), "connect" | "timeout")
                && !e.message.starts_with("origin HTTP")
        });
        let result = response.and_then(|r| partial.receive(r, expected.as_deref()));
        let e = match result {
            Ok(done) => break Ok(done),
            Err(e) => e,
        };
        let transient = matches!(e.code.as_str(), "connect" | "timeout" | "busy");
        if offset > 0 && !restarted && e.code == "conflict" {
            partial.file.set_len(0)?;
            partial.etag = None;
            restarted = true;
            continue;
        }
        if via == Via::Auto && !remote && !switched && no_connection {
            switched = true;
            remote = true;
            last_proxy = Some(e.message);
            continue;
        }
        if remote && switched && e.code == "unsupported" && remaining > 0 {
            remote = false;
        } else if !transient || remaining == 0 {
            break Err((e, transient));
        }
        remaining -= 1;
        std::thread::sleep(Duration::from_millis(250 * attempts as u64));
    };
    let (bytes, digest, resumed) = match result {
        Ok(done) => done,
        Err((e, transient)) => {
            let keep = transient
                && partial.file.metadata()?.len() > 0
                && (partial.etag.is_some() || expected.is_some());
            if !keep {
                partial.cleanup();
            }
            let hint = if keep {
                "; rerun the same fetch to resume"
            } else {
                ""
            };
            let route = if remote { "peer" } else { "proxy" };
            let reason = last_proxy
                .filter(|_| remote)
                .map(|s| format!("proxy: {s}; "))
                .unwrap_or_default();
            let msg = format!("{reason}{route}: {}{hint}", e.message);
            return Err(AppError::new(
                &e.code,
                crate::client::output::clip_line(&msg.replace(['\r', '\n'], " "), 600).0,
            ));
        }
    };
    let publish = fs::hard_link(partial.dir.join("data"), out);
    partial.cleanup();
    publish.map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            AppError::conflict("output appeared during fetch; choose another --out")
        } else {
            AppError::io(format!("cannot publish download: {e}"))
        }
    })?;
    let route = if remote { "peer" } else { "proxy" };
    let path =
        crate::client::output::clip_line(&out.to_string_lossy().replace(['\n', '\r'], " "), 1200).0;
    if json_output {
        println!(
            "{}",
            json!({"out":path,"bytes":bytes,"sha256":digest,"via":route,"attempts":attempts,"resumed_bytes":resumed})
        );
    } else {
        println!("{route} {bytes} bytes sha256={digest} {path}");
    }
    Ok(0)
}
