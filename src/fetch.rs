//! HTTP(S) artifact download. Both paths use the peer's network policy.
//! A resumed request never appends a 200 response to an existing prefix.
mod origin;

use crate::client::Client;
use crate::error::{AppError, Result};
use crate::update::human;
use crate::{frame, platform, util};
use ring::digest::{Context, SHA256};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::fs::{self, File};
use std::io::{BufRead, Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

pub const STALL: Duration = Duration::from_secs(30);
const DEADLINE: Duration = Duration::from_secs(30 * 60);
/// One short stderr line per interval, so at most 60 per 30-minute body.
const PROGRESS_EVERY: Duration = Duration::from_secs(30);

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

/// Bytes on disk and the expected size (0 = unknown) for progress lines.
#[derive(Default)]
struct Meter {
    got: AtomicU64,
    total: AtomicU64,
}

impl Meter {
    fn line(&self, last: u64, every: Duration, waited: u64, source: &str) -> String {
        let got = self.got.load(Ordering::Relaxed);
        // The peer sends nothing until its own download has finished.
        if got == last {
            return format!(
                "[agent-cli-x: fetch waiting for data from {source}, {waited}s elapsed]"
            );
        }
        let of = match self.total.load(Ordering::Relaxed) {
            0 => String::new(),
            n => format!(" of {}", human(n)),
        };
        let rate = got.saturating_sub(last) as f64 / every.as_secs_f64();
        format!(
            "[agent-cli-x: fetched {}{of}, {}/s]",
            human(got),
            human(rate as u64)
        )
    }

    /// Report until the returned sender is dropped.
    fn watch(self: &Arc<Self>, source: String) -> mpsc::Sender<()> {
        let (stop, stopped) = mpsc::channel();
        let meter = Arc::clone(self);
        std::thread::spawn(move || {
            let started = Instant::now();
            let mut last = meter.got.load(Ordering::Relaxed);
            while stopped.recv_timeout(PROGRESS_EVERY) == Err(mpsc::RecvTimeoutError::Timeout) {
                let waited = started.elapsed().as_secs();
                eprintln!("{}", meter.line(last, PROGRESS_EVERY, waited, &source));
                last = meter.got.load(Ordering::Relaxed);
            }
        });
        stop
    }
}

struct Metered {
    body: Box<dyn BufRead>,
    meter: Arc<Meter>,
}

impl Read for Metered {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.body.read(buf)?;
        self.meter.got.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

impl BufRead for Metered {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        self.body.fill_buf()
    }

    fn consume(&mut self, n: usize) {
        self.body.consume(n);
        self.meter.got.fetch_add(n as u64, Ordering::Relaxed);
    }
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

    /// Create `out` from the verified data without replacing an existing file.
    /// If that fails, keep the data and say where it is.
    fn publish(
        self,
        out: &Path,
        link: impl FnOnce(&Path, &Path) -> std::io::Result<()>,
    ) -> Result<()> {
        let data = self.dir.join("data");
        // Hold the lock while linking: both names share the same content.
        let mut result = link(&data, out);
        if result
            .as_ref()
            .is_err_and(|e| e.kind() != std::io::ErrorKind::AlreadyExists)
        {
            // exFAT, FAT32 and some network shares have no hard links.
            // Reserve the name first, then move the data over our own empty file.
            result = File::create_new(out).map(drop);
            if result.is_ok() {
                drop(self.file);
                result = fs::rename(&data, out);
                if result.is_err() {
                    let _ = fs::remove_file(out);
                }
            }
        }
        if let Err(e) = result {
            let kept = format!("verified download kept at {}", data.display());
            return Err(if e.kind() == std::io::ErrorKind::AlreadyExists {
                AppError::conflict(format!("output appeared during fetch; {kept}"))
            } else {
                AppError::io(format!("cannot publish download: {e}; {kept}"))
            });
        }
        // The data file is gone after a move and a spare name after a link.
        let _ = fs::remove_file(data);
        let _ = fs::remove_file(self.dir.join("state"));
        let _ = fs::remove_dir(self.dir);
        Ok(())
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
        let meter = Arc::new(Meter::default());
        let source = if remote {
            client.name.as_str()
        } else {
            "origin"
        };
        let _watch = meter.watch(source.to_owned());
        let response = open(client, &req, remote).map(|mut r| {
            meter.got.store(r.start, Ordering::Relaxed);
            let total = r.len.map_or(0, |n| r.start + n);
            meter.total.store(total, Ordering::Relaxed);
            r.body = Box::new(Metered {
                body: r.body,
                meter: Arc::clone(&meter),
            });
            r
        });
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
    partial.publish(out, |data, out| fs::hard_link(data, out))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn staged(name: &str) -> (PathBuf, PathBuf, Partial) {
        let root = std::env::temp_dir().join(format!("acx-{name}-{}", util::random_hex(8)));
        let out = root.join("asset.bin");
        let mut partial = Partial::new(&out, "http://host/asset").unwrap();
        partial.file.write_all(b"verified").unwrap();
        (root, out, partial)
    }

    fn no_links(_: &Path, _: &Path) -> std::io::Result<()> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    #[test]
    fn publish_works_with_and_without_hard_links() {
        for links in [true, false] {
            let (root, out, partial) = staged("publish");
            let link = |a: &Path, b: &Path| {
                if links {
                    fs::hard_link(a, b)
                } else {
                    no_links(a, b)
                }
            };
            partial.publish(&out, link).unwrap();
            assert_eq!(fs::read(&out).unwrap(), b"verified");
            assert_eq!(fs::read_dir(&root).unwrap().count(), 1, "staging removed");
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn failed_publish_keeps_both_the_existing_file_and_the_download() {
        for links in [true, false] {
            let (root, out, partial) = staged("conflict");
            let data = partial.dir.join("data");
            fs::write(&out, "theirs").unwrap();
            let link = |a: &Path, b: &Path| {
                if links {
                    fs::hard_link(a, b)
                } else {
                    no_links(a, b)
                }
            };
            let e = partial.publish(&out, link).unwrap_err();
            assert_eq!(e.code, "conflict");
            assert!(
                e.message.contains(&*data.to_string_lossy()),
                "{}",
                e.message
            );
            assert_eq!(fs::read(&out).unwrap(), b"theirs");
            assert_eq!(fs::read(&data).unwrap(), b"verified");
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn progress_counts_received_bytes_and_reports_waiting() {
        let meter = Arc::new(Meter::default());
        meter.total.store(4 << 20, Ordering::Relaxed);
        let every = Duration::from_secs(2);
        assert!(meter
            .line(0, every, 30, "B")
            .contains("waiting for data from B, 30s"));
        let mut body = Metered {
            body: Box::new(std::io::Cursor::new(vec![b'x'; 2 << 20])),
            meter: Arc::clone(&meter),
        };
        body.read_exact(&mut vec![0; 1 << 20]).unwrap();
        body.read_until(b'\n', &mut Vec::new()).unwrap();
        assert_eq!(meter.got.load(Ordering::Relaxed), 2 << 20);
        let line = meter.line(0, every, 30, "B");
        assert!(line.contains("2.0MB of 4.0MB, 1.0MB/s"), "{line}");
    }
}
