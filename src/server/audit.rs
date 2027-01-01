//! Append-only UTC daily files in `<home>/audit/`. Only the server prunes them.

use crate::util;
use serde_json::{json, Value};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Duration;

const DAY: u64 = 86_400;

pub struct Audit {
    dir: PathBuf,
    lock: Mutex<()>,
}

impl Audit {
    pub fn new(dir: PathBuf) -> Self {
        let _ = fs::create_dir_all(&dir);
        Self {
            dir,
            lock: Mutex::new(()),
        }
    }

    // Use the idle main thread after the listeners start. This also runs
    // on quiet peers and never delays a request or a detached job runner.
    pub fn maintain(&self, days: u32) -> ! {
        if days == 0 {
            loop {
                std::thread::park();
            }
        }
        loop {
            let now = util::unix_now();
            if let Err(err) = self.prune(now, days) {
                crate::slog!("audit cleanup failed: {err}");
            }
            let next = now - now % DAY + DAY;
            std::thread::sleep(Duration::from_secs(
                next.saturating_sub(util::unix_now()).min(DAY),
            ));
        }
    }

    fn prune(&self, now: u64, days: u32) -> std::io::Result<()> {
        if days == 0 || !self.dir.symlink_metadata()?.is_dir() {
            return Ok(());
        }
        let oldest = util::unix_iso(now.saturating_sub(u64::from(days - 1) * DAY));
        let mut failure = None;
        for entry in fs::read_dir(&self.dir)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some(day) = name.to_str().and_then(|s| s.strip_suffix(".jsonl")) else {
                continue;
            };
            // Reuse the calendar parser to reject invalid dates such as Feb 30.
            if day.len() != 10
                || day >= &oldest[..10]
                || !day
                    .parse::<toml::value::Datetime>()
                    .is_ok_and(|d| d.date.is_some())
                || !entry.file_type()?.is_file()
            {
                continue;
            }
            if let Err(err) = fs::remove_file(entry.path()) {
                if err.kind() != std::io::ErrorKind::NotFound {
                    failure = Some(err);
                }
            }
        }
        failure.map_or(Ok(()), Err)
    }

    /// `caller` 是通过鉴权的 token 名称（默认 token 为 `default`，鉴权失败为空）。
    pub fn log(&self, ip: &str, caller: &str, op: &str, ok: bool, detail: Value) {
        let ts = util::now_iso();
        let line =
            json!({"ts": ts, "ip": ip, "caller": caller, "op": op, "ok": ok, "detail": detail});
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let path = self.dir.join(format!("{}.jsonl", &ts[..10]));
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
            let _ = writeln!(f, "{line}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Policy;

    #[test]
    fn retention_uses_utc_dates_and_only_regular_audit_files() {
        let dir = std::env::temp_dir().join(format!("audit-{}", util::random_hex(8)));
        fs::create_dir(&dir).unwrap();
        let audit = Audit::new(dir.clone());
        let now = 1_711_670_400; // 2024-03-29 00:00 UTC
        assert_eq!(&util::unix_iso(now)[..10], "2024-03-29");
        let policy: Policy = toml::from_str("").unwrap();
        assert_eq!(policy.audit_retention_days, 30);
        assert_eq!(Policy::default().audit_retention_days, 30);
        let forever: Policy = toml::from_str("audit_retention_days = 0").unwrap();
        let old = dir.join("2024-02-28.jsonl");
        let boundary = dir.join("2024-02-29.jsonl");
        fs::write(&old, "").unwrap();
        fs::write(&boundary, "").unwrap();
        let keep = [
            "2024-03-29.jsonl",
            "2024-03-30.jsonl",
            "2023-02-29.jsonl",
            "2020-00-01.jsonl",
            "2000-01-01.jsonl.old",
            "notes.jsonl",
        ];
        for name in keep {
            fs::write(dir.join(name), "").unwrap();
        }
        fs::create_dir(dir.join("2000-01-01.jsonl")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&old, dir.join("1999-01-01.jsonl")).unwrap();
        audit.prune(now, forever.audit_retention_days).unwrap();
        assert!(old.exists());
        audit
            .prune(now + DAY - 1, policy.audit_retention_days)
            .unwrap();
        assert!(!old.exists());
        assert!(boundary.exists());
        audit.prune(now + DAY, policy.audit_retention_days).unwrap();
        assert!(!boundary.exists());
        #[cfg(unix)]
        assert!(dir.join("1999-01-01.jsonl").is_symlink());
        assert!(dir.join("2000-01-01.jsonl").is_dir());
        for name in keep {
            assert!(dir.join(name).exists(), "{name}");
        }
        fs::remove_dir_all(dir).unwrap();
    }
}
