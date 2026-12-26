//! Shared HTTP reader for the proxy tunnel and the on-peer download.
//! Each redirect goes through the same authorized dialer as the first URL.
use super::{Request, Response};
use crate::error::{AppError, Result};
use crate::{http, tls};
use rustls::{pki_types::ServerName, ClientConnection, StreamOwned};
use std::io::{BufReader, Read, Write};

struct Url {
    tls: bool,
    host: String,
    port: u16,
    authority: String,
    path: String,
}

fn invalid() -> AppError {
    AppError::bad_request("expected an HTTP(S) URL without credentials; percent-encode spaces")
}

impl Url {
    fn parse(url: &str) -> Result<Self> {
        let url = url.split('#').next().unwrap_or_default();
        if url.len() > 8192
            || url.contains('\\')
            || url.chars().any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(invalid());
        }
        let (scheme, rest) = url.split_once("://").ok_or_else(invalid)?;
        let tls = match scheme.to_ascii_lowercase().as_str() {
            "https" => true,
            "http" => false,
            _ => return Err(invalid()),
        };
        let cut = rest.find(['/', '?']).unwrap_or(rest.len());
        let (authority, path) = rest.split_at(cut);
        let (host, port) = if let Some(v6) = authority.strip_prefix('[') {
            let (ip, tail) = v6.split_once(']').ok_or_else(invalid)?;
            ip.parse::<std::net::Ipv6Addr>().map_err(|_| invalid())?;
            (
                ip,
                if tail.is_empty() {
                    None
                } else {
                    Some(tail.strip_prefix(':').ok_or_else(invalid)?)
                },
            )
        } else {
            let (host, port) = authority
                .split_once(':')
                .map_or((authority, None), |(h, p)| (h, Some(p)));
            if host.is_empty()
                || host.len() > 255
                || !host
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b".-_".contains(&b))
            {
                return Err(invalid());
            }
            (host, port)
        };
        let port = match port {
            Some(p) => p
                .parse::<u16>()
                .ok()
                .filter(|p| *p > 0)
                .ok_or_else(invalid)?,
            None if tls => 443,
            None => 80,
        };
        let path = if path.starts_with('/') {
            path.to_string()
        } else {
            format!("/{path}")
        };
        Ok(Self {
            tls,
            host: host.into(),
            port,
            authority: authority.into(),
            path,
        })
    }

    fn redirect(&self, location: &str) -> Result<Self> {
        let scheme = if self.tls { "https" } else { "http" };
        let base = format!("{scheme}://{}", self.authority);
        let path = self.path.split('?').next().unwrap_or("/");
        let next = if location.starts_with("//") {
            format!("{scheme}:{location}")
        } else if location.starts_with('/') {
            format!("{base}{location}")
        } else if location.starts_with('?') {
            format!("{base}{path}{location}")
        } else if location
            .split(['/', '?'])
            .next()
            .unwrap_or("")
            .contains(':')
        {
            location.to_owned()
        } else {
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d);
            let mut dir = dir;
            let mut rel = location;
            loop {
                if let Some(rest) = rel.strip_prefix("../") {
                    dir = dir.rsplit_once('/').map_or("", |(d, _)| d);
                    rel = rest;
                } else if let Some(rest) = rel.strip_prefix("./") {
                    rel = rest;
                } else {
                    break;
                }
            }
            format!("{base}{dir}/{rel}")
        };
        let next = Self::parse(&next)?;
        if self.tls && !next.tls {
            return Err(AppError::denied("refused HTTPS to HTTP redirect"));
        }
        Ok(next)
    }
}

pub(super) fn validate(url: &str) -> Result<()> {
    Url::parse(url).map(|_| ())
}

pub(super) fn strong(tag: &str) -> bool {
    tag.len() >= 2
        && tag.len() <= 512
        && tag.starts_with('"')
        && tag.ends_with('"')
        && tag.as_bytes()[1..tag.len() - 1]
            .iter()
            .all(|b| (33..=126).contains(b) && *b != b'"')
}

trait Socket: Read + Write {}
impl<T: Read + Write> Socket for T {}

fn request<S: Read + Write + 'static>(
    u: &Url,
    stream: S,
    req: &Request,
) -> Result<(http::ResponseHead, BufReader<Box<dyn Socket>>)> {
    let mut io: Box<dyn Socket> = if u.tls {
        let name = ServerName::try_from(u.host.clone()).map_err(|_| invalid())?;
        let tls = ClientConnection::new(tls::origin_config()?, name)
            .map_err(|e| AppError::internal(e.to_string()))?;
        Box::new(StreamOwned::new(tls, stream))
    } else {
        Box::new(stream)
    };
    let mut range = String::new();
    if req.offset > 0 {
        range = format!("Range: bytes={}-\r\n", req.offset);
        if let Some(tag) = &req.etag {
            if !strong(tag) {
                return Err(AppError::bad_request("invalid resume validator"));
            }
            range.push_str(&format!("If-Range: {tag}\r\n"));
        }
    }
    http::write_get(&mut io, &u.authority, &u.path, &range).map_err(super::network)?;
    let mut r = BufReader::new(io);
    let head = http::read_response_head(&mut r).map_err(|e| {
        if e.message.contains("certificate") {
            AppError::denied("origin TLS certificate verification failed")
        } else {
            AppError::connect("no valid HTTP response from origin")
        }
    })?;
    Ok((head, r))
}

fn range_length(head: &http::ResponseHead, req: &Request) -> Result<u64> {
    let bad = || AppError::conflict("unexpected Content-Range; restart download");
    let range = head
        .header("content-range")
        .and_then(|s| s.strip_prefix("bytes "))
        .ok_or_else(bad)?;
    let (span, total) = range.split_once('/').ok_or_else(bad)?;
    let (start, end) = span.split_once('-').ok_or_else(bad)?;
    let parse = |s: &str| s.parse::<u64>().map_err(|_| bad());
    let (start, end, total) = (parse(start)?, parse(end)?, parse(total)?);
    if start != req.offset || start == 0 || end.checked_add(1) != Some(total) || start >= total {
        return Err(bad());
    }
    if let (Some(expected), Some(tag)) = (&req.etag, head.header("etag")) {
        if expected != tag {
            return Err(AppError::conflict("origin changed during resume"));
        }
    }
    Ok(total - start)
}

pub(super) fn get<S: Read + Write + 'static>(
    req: &Request,
    mut dial: impl FnMut(&str, u16) -> Result<S>,
) -> Result<Response> {
    let mut u = Url::parse(&req.url)?;
    for _ in 0..=8 {
        let (head, r) = request(&u, dial(&u.host, u.port)?, req)?;
        let status = head.status;
        match status {
            301 | 302 | 303 | 307 | 308 => {
                u = u.redirect(
                    head.header("location")
                        .ok_or_else(|| AppError::bad_request("redirect without Location"))?,
                )?;
                continue;
            }
            200 | 206 => {}
            408 | 429 | 500..=599 => {
                return Err(AppError::connect(format!("origin HTTP {status}")))
            }
            416 if req.offset > 0 => return Err(AppError::conflict("origin refused resume range")),
            404 => return Err(AppError::not_found("origin HTTP 404; check download URL")),
            _ => {
                return Err(AppError::bad_request(format!(
                    "origin HTTP {status}; check download URL or access"
                )))
            }
        }
        let chunked = match head.header("transfer-encoding") {
            None => false,
            Some(v) if v.eq_ignore_ascii_case("chunked") => true,
            _ => return Err(AppError::bad_request("unsupported Transfer-Encoding")),
        };
        let mut len = head
            .header("content-length")
            .map(|l| l.parse::<u64>())
            .transpose()
            .map_err(|_| AppError::bad_request("invalid Content-Length"))?;
        if (status == 200 && head.header("content-range").is_some())
            || (chunked && len.is_some())
            || ["content-length", "transfer-encoding", "content-range"]
                .iter()
                .any(|key| {
                    head.headers
                        .iter()
                        .filter(|(k, _)| k.eq_ignore_ascii_case(key))
                        .count()
                        > 1
                })
        {
            return Err(AppError::bad_request("ambiguous origin response length"));
        }
        let start = if status == 206 {
            let n = range_length(&head, req)?;
            if len.is_some_and(|l| l != n) {
                return Err(AppError::conflict("Content-Range length mismatch"));
            }
            len = Some(n);
            req.offset
        } else {
            0
        };
        let etag = head.header("etag").filter(|v| strong(v)).map(str::to_owned);
        return Ok(Response {
            body: Box::new(r),
            chunked,
            len,
            start,
            etag,
            sha256: None,
            incomplete: false,
        });
    }
    Err(AppError::bad_request("too many redirects (limit 8)"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_url_validation_and_redirects() {
        for bad in [
            "file:///tmp/file",
            "ftp://host",
            "http://user:password@example.org",
            "http://host:0",
            "https://bad:bad",
            "http://h/ok\r\nX: injected",
            "http://host\\bad",
            "http:///file",
        ] {
            assert!(validate(bad).is_err(), "{bad}");
        }
        let url = Url::parse("https://[::1]:9443/download/build?sig=one").unwrap();
        assert_eq!(url.host, "::1");
        assert_eq!(url.port, 9443);
        assert_eq!(
            url.redirect("?sig=two").unwrap().path,
            "/download/build?sig=two"
        );
        assert_eq!(url.redirect("../latest#file").unwrap().path, "/latest");
        assert_eq!(
            url.redirect("//cdn.example.org/lib").unwrap().host,
            "cdn.example.org"
        );
        assert!(url.redirect("http://host/path").is_err());
        assert!(url.redirect("file:///secret").is_err());
        assert!(!strong("W/\"weak\""));
        assert!(!strong("\"tag\r\nbad\""));
    }

    #[test]
    fn fetch_rejects_wrong_ranges_and_entity_changes() {
        let req = Request {
            url: "https://example.org".into(),
            offset: 4,
            etag: Some("\"v1\"".into()),
        };
        let head = |range: &str, tag: &str| http::ResponseHead {
            status: 206,
            headers: vec![
                ("content-range".into(), range.into()),
                ("etag".into(), tag.into()),
            ],
        };
        assert_eq!(
            range_length(&head("bytes 4-9/10", "\"v1\""), &req).unwrap(),
            6
        );
        for range in [
            "bytes 0-9/10",
            "bytes 4-8/10",
            "bytes 4-9/*",
            "bytes 4-18446744073709551615/10",
        ] {
            assert!(range_length(&head(range, "\"v1\""), &req).is_err());
        }
        assert!(range_length(&head("bytes 4-9/10", "\"v2\""), &req).is_err());
    }
}
