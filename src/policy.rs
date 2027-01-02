//! Local owner operations. A scoped grant never replaces the caller's role.
use crate::{
    config::{self, RestrictedProfile, TokenEntry},
    error::{AppError, Result},
    platform, util,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::Path,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Lease {
    pub digest: String,
    pub until: u64,
}

pub const MAX_SECONDS: u64 = 90 * 86400;
pub fn duration(raw: &str) -> std::result::Result<u64, String> {
    let s = raw.trim().to_ascii_lowercase();
    let (n, mult) = match s.as_bytes().last() {
        Some(b's') => (&s[..s.len() - 1], 1),
        Some(b'm') => (&s[..s.len() - 1], 60),
        Some(b'h') => (&s[..s.len() - 1], 3600),
        Some(b'd') => (&s[..s.len() - 1], 86400),
        _ => (s.as_str(), 3600),
    };
    n.parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(mult))
        .filter(|v| (1..=MAX_SECONDS).contains(v) && n.bytes().all(|b| b.is_ascii_digit()))
        .ok_or_else(|| "expected 1s to 90d (s/m/h/d, bare numbers are hours)".into())
}

#[derive(
    Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, clap::ValueEnum,
)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Exec,
    Write,
    Upload,
    Download,
    Network,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Override {
    pub locked: bool,
    pub until: Option<u64>,
}
impl TokenEntry {
    /// The permission without any temporary grant.
    fn baseline(&self, scope: Scope) -> bool {
        let Some(profile) = &self.restricted else {
            return true;
        };
        if self.scopes.get(&scope).is_some_and(|s| s.locked) {
            return false;
        }
        match scope {
            Scope::Upload => profile.upload,
            Scope::Download => profile.download,
            _ => true,
        }
    }
    /// When an enabled scope ends without further owner action (`u64::MAX`
    /// for never). `None` while it is disabled.
    fn lapses(&self, scope: Scope, now: u64) -> Option<u64> {
        if self.expired(now) {
            return None;
        }
        let end = self.expires.unwrap_or(u64::MAX);
        if self.baseline(scope) {
            return Some(end);
        }
        let grant = self.scopes.get(&scope)?.until?;
        (now < grant).then_some(grant.min(end))
    }
    pub fn enabled(&self, scope: Scope, now: u64) -> bool {
        self.lapses(scope, now).is_some()
    }
    /// Only the sandbox can stop a shell from writing. Elsewhere a write lock
    /// has no effect unless execution ends no later than write access.
    fn write_lock_ineffective(&self, now: u64) -> bool {
        self.restricted.as_ref().is_some_and(|p| !p.sandbox)
            && self.lapses(Scope::Exec, now) > self.lapses(Scope::Write, now)
    }
    pub fn permits(&self, path: &str, now: u64) -> bool {
        match path {
            "/v1/exec" | "/v1/exec/stdin" | "/v1/jobs/start" => self.enabled(Scope::Exec, now),
            "/v1/fs/write" | "/v1/fs/edit" | "/v1/fs/rm" | "/v1/fs/put" => {
                self.enabled(Scope::Write, now)
            }
            _ => true,
        }
    }
}

#[derive(clap::Subcommand)]
pub enum Command {
    /// Run an approved fixed action on a sandbox peer
    Run { peer: String, operation: String },
    /// Approve one owner-defined action for an isolated token
    Approve {
        name: String,
        operation: String,
        #[arg(long,value_parser=duration)]
        ttl: u64,
        #[arg(long)]
        reason: String,
    },
    /// Withdraw access to a named action
    Withdraw {
        name: String,
        operation: String,
        #[arg(long)]
        reason: String,
    },
    /// Show effective API permissions, locks and expiry
    #[command(visible_alias = "explain")]
    Status { name: String },
    /// Temporarily enable one API capability without changing identity
    #[command(visible_alias = "unlock")]
    Grant {
        name: String,
        scope: Scope,
        #[arg(long,value_parser=duration)]
        ttl: u64,
        #[arg(long)]
        reason: String,
    },
    /// Cancel a temporary grant and return to the previous policy
    Revoke {
        name: String,
        scope: Scope,
        #[arg(long)]
        reason: String,
    },
    /// Disable a capability, including any current grant
    Lock {
        name: String,
        scope: Scope,
        #[arg(long)]
        reason: String,
    },
    /// Renew or shorten a restricted pairing without changing its secret
    Renew {
        name: String,
        #[arg(long,value_parser=duration)]
        ttl: u64,
        #[arg(long)]
        reason: String,
    },
    /// Show the last 50 local policy changes for a caller
    History { name: String },
}

pub fn writer(home: &Path) -> Result<File> {
    let f = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(home.join("tokens.lock"))?;
    platform::lock_exclusive(&f, true)?;
    Ok(f)
}

fn print_result(v: Value, machine: bool) -> Result<i32> {
    if machine {
        println!("{v}")
    } else {
        println!("{v:#}")
    }
    Ok(0)
}

fn history(home: &Path, name: &str) -> Result<Value> {
    let mut events = std::collections::VecDeque::new();
    let mut omitted = 0;
    let dir = home.join("audit");
    for day in 0..90 {
        let d = util::unix_iso(util::unix_now().saturating_sub(day * 86400));
        let file = dir.join(format!("{}.jsonl", &d[..10]));
        let f = match File::open(file) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        let mut today = std::collections::VecDeque::new();
        for line in BufReader::new(f).lines() {
            let line = line?;
            if !line.contains("\"op\":\"policy\"") {
                continue;
            }
            if let Ok(v) = serde_json::from_str::<Value>(&line) {
                if v["op"] == "policy" && v["detail"]["name"] == name {
                    today.push_front(v);
                    if today.len() > 50 {
                        today.pop_back();
                        omitted += 1;
                    }
                }
            }
        }
        for v in today {
            if events.len() < 50 {
                events.push_back(v)
            } else {
                omitted += 1
            }
        }
    }
    Ok(json!({"events":events,"omitted":omitted,"window_days":90,"source":"local audit/*.jsonl"}))
}

pub fn run(cmd: Command, machine: bool) -> Result<i32> {
    let home = config::home_dir();
    let mut task = None;
    let (name, action, scope, ttl, reason) = match cmd {
        Command::Run { peer, operation } => {
            let v = crate::client::Client::load(&peer)?.call(
                "/v1/action",
                &json!({"action":operation}),
                std::time::Duration::from_secs(70),
            )?;
            let code = v["code"].as_i64().unwrap_or(1) as i32;
            if machine {
                print_result(v, true)?;
            } else {
                print!("{}", v["stdout"].as_str().unwrap_or(""));
                if v["truncated"] == true {
                    eprintln!("Action output capped at 64 KiB; ask the owner to narrow the action");
                }
            }
            return Ok(code);
        }
        Command::Approve {
            name,
            operation,
            ttl,
            reason,
        } => {
            task = Some(operation);
            (name, "approve", None, Some(ttl), reason)
        }
        Command::Withdraw {
            name,
            operation,
            reason,
        } => {
            task = Some(operation);
            (name, "withdraw", None, None, reason)
        }
        Command::History { name } => return print_result(history(&home, &name)?, machine),
        Command::Status { name } => (name, "status", None, None, String::new()),
        Command::Grant {
            name,
            scope,
            ttl,
            reason,
        } => (name, "grant", Some(scope), Some(ttl), reason),
        Command::Lock {
            name,
            scope,
            reason,
        } => (name, "lock", Some(scope), None, reason),
        Command::Revoke {
            name,
            scope,
            reason,
        } => (name, "revoke", Some(scope), None, reason),
        Command::Renew { name, ttl, reason } => (name, "renew", None, Some(ttl), reason),
    };
    let _guard = writer(&home)?;
    let mut tokens = config::load_tokens(&home)?;
    let e = tokens
        .tokens
        .get_mut(&name)
        .ok_or_else(|| AppError::not_found("expected a named restricted token"))?;
    if e.restricted.is_none() {
        return Err(AppError::bad_request(
            "only restricted tokens support scoped policy",
        ));
    }
    let now = util::unix_now();
    let until = ttl.map(|v| now + v);
    if action != "status" {
        if !(3..=160).contains(&reason.trim().chars().count())
            || reason.chars().any(char::is_control)
        {
            return Err(AppError::bad_request(
                "supply a short ticket or reason (3-160 characters)",
            ));
        }
        if scope == Some(Scope::Network) && !e.restricted.as_ref().is_some_and(|p| p.sandbox) {
            return Err(AppError::bad_request(
                "network control requires a Linux sandbox",
            ));
        }
        if let Some(op) = &task {
            if !e.restricted.as_ref().is_some_and(|p| p.sandbox) {
                return Err(AppError::denied("action requires sandbox"));
            }
            if let Some(deadline) = until {
                if e.expires.is_some_and(|t| deadline > t) {
                    return Err(AppError::bad_request("action exceeds token lifetime"));
                }
                let digest = crate::server::actions::digest(&home, op)?;
                e.actions.insert(
                    op.clone(),
                    Lease {
                        until: deadline,
                        digest,
                    },
                );
            } else {
                e.actions.remove(op);
            }
        } else if let Some(scope) = scope {
            let state = e.scopes.entry(scope).or_default();
            match action {
                "grant" => {
                    if e.expires.is_some_and(|t| until.is_some_and(|u| u > t)) {
                        return Err(AppError::bad_request(
                            "grant exceeds token lifetime; renew the restricted token first",
                        ));
                    }
                    state.until = until;
                }
                "lock" => {
                    state.locked = true;
                    state.until = None;
                }
                _ => state.until = None,
            }
            if matches!(scope, Scope::Exec | Scope::Write) && e.write_lock_ineffective(now) {
                return Err(AppError::bad_request(if scope == Scope::Write {
                    "without a Linux sandbox, exec can still write files; lock exec first, or reissue access with --sandbox"
                } else {
                    "write is locked, and without a Linux sandbox exec could still write files; grant write first, for longer than exec"
                }));
            }
        } else {
            if e.expired(now) {
                return Err(AppError::bad_request(
                    "rotate expired credentials before reuse",
                ));
            }
            let deadline =
                until.ok_or_else(|| AppError::bad_request("renewal requires a duration"))?;
            e.expires = Some(deadline);
            for task in e.actions.values_mut() {
                task.until = task.until.min(deadline);
            }
            for state in e.scopes.values_mut() {
                state.until = state.until.map(|t| t.min(deadline));
            }
        }
    }
    let status = json!({"name":name,"profile":e.restricted,"expires":e.expires.map(util::unix_iso),"expired":e.expired(now),
"actions":e.actions.iter().map(|(k,v)|(k,util::unix_iso(v.until))).collect::<std::collections::BTreeMap<_,_>>(),"scopes":e.scopes,"effective":{"exec":e.enabled(Scope::Exec,now),"write":e.enabled(Scope::Write,now),
        "upload":e.enabled(Scope::Upload,now)&&e.enabled(Scope::Write,now),"download":e.enabled(Scope::Download,now),"network_policy_allowed":e.enabled(Scope::Network,now)}});
    if action == "status" && e.write_lock_ineffective(now) {
        eprintln!("Write is locked only for file APIs: exec can still write files without a Linux sandbox. Run `agent-cli-x policy lock {name} exec --reason TICKET` to stop both.");
    }
    if action != "status" {
        let dir = home.join("audit");
        fs::create_dir_all(&dir)?;
        let ts = util::unix_iso(now);
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(format!("{}.jsonl", &ts[..10])))?;
        let mut event = json!({"op":"policy","ts":ts,"caller":"local-owner","ip":"local","ok":false,
            "detail":{"name":name,"action":action,"operation":task,"scope":scope,"until":until,"reason":reason,"phase":"requested"}});
        writeln!(f, "{event}")?;
        f.sync_data()?;
        config::save_tokens(&home, &tokens)?;
        event["ok"] = json!(true);
        event["detail"]["phase"] = json!("applied");
        writeln!(f, "{event}")?;
        f.sync_data()?;
    }
    print_result(status, machine)
}

/// What a request was authorized to do. Running work carries a copy and
/// continues while the current token still allows all of it.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Permit {
    // Jobs store this on disk. Never persist a bearer credential or its
    // reusable storage record.
    credential: String,
    no_relay: bool,
    restricted: Option<RestrictedProfile>,
    /// Enabled scopes and when each one lapses.
    scopes: BTreeMap<Scope, u64>,
}

pub fn permit(entry: &TokenEntry, now: u64) -> Permit {
    use Scope::*;
    Permit {
        credential: util::sha256_hex(format!("exec:{}", entry.sha256).as_bytes()),
        no_relay: entry.no_relay,
        restricted: entry.restricted.clone(),
        scopes: [Exec, Write, Upload, Download, Network]
            .into_iter()
            .filter_map(|s| Some((s, entry.lapses(s, now)?)))
            .collect(),
    }
}

impl Permit {
    /// Whether work started under `old` may continue. Extra permissions never
    /// end it. Transfers and execution check their own scope separately.
    pub fn covers(&self, old: &Permit) -> bool {
        self.credential == old.credential
            && (old.no_relay || !self.no_relay)
            && match (&self.restricted, &old.restricted) {
                (None, _) => true,
                (Some(_), None) => false,
                // These fields also separate job histories.
                (Some(new), Some(old)) => {
                    new.workspace == old.workspace
                        && new.sandbox == old.sandbox
                        && new.read_project_env == old.read_project_env
                }
            }
            && [Scope::Write, Scope::Network]
                .iter()
                .all(|s| !old.scopes.contains_key(s) || self.scopes.contains_key(s))
    }

    fn lapsed(&self, scope: Scope, now: u64) -> bool {
        self.scopes.get(&scope).is_none_or(|end| now >= *end)
    }
}

pub struct Monitor<'a> {
    home: &'a Path,
    name: &'a str,
    permit: Option<&'a Permit>,
    /// The last authorization read from disk.
    current: Option<Permit>,
    scope: Scope,
    next: std::time::Instant,
}
impl<'a> Monitor<'a> {
    pub fn new(home: &'a Path, name: &'a str, permit: Option<&'a Permit>) -> Self {
        Self {
            home,
            name,
            permit,
            current: None,
            scope: Scope::Exec,
            next: std::time::Instant::now(),
        }
    }
    pub fn transfer(ctx: &'a crate::server::Ctx, scope: Scope) -> Self {
        Self {
            scope,
            ..Self::new(&ctx.st.home, &ctx.caller, ctx.permit.as_ref())
        }
    }
    pub fn check(&mut self) -> Result<()> {
        if !self.valid() {
            return Err(AppError::denied("authorization withdrawn"));
        }
        Ok(())
    }
    pub fn valid(&mut self) -> bool {
        let Some(held) = self.permit else {
            return true;
        };
        let now = std::time::Instant::now();
        if now < self.next {
            return true;
        }
        self.next = now + std::time::Duration::from_millis(500);
        let at = util::unix_now();
        match config::load_tokens(self.home) {
            Ok(t) => match t.tokens.get(self.name) {
                Some(e) => self.current = Some(permit(e, at)),
                None => return false,
            },
            // Like request authentication, keep the last known authorization
            // after a bad edit. Its own deadlines still apply.
            Err(_) => {
                let last = self.current.as_ref().unwrap_or(held);
                return !last.lapsed(self.scope, at)
                    && [Scope::Write, Scope::Network]
                        .into_iter()
                        .all(|s| !held.scopes.contains_key(&s) || !last.lapsed(s, at));
            }
        }
        self.current
            .as_ref()
            .is_some_and(|p| !p.lapsed(self.scope, at) && p.covers(held))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scoped_expiry_and_locks() {
        let mut token = TokenEntry {
            sha256: String::new(),
            created: String::new(),
            expires: Some(500),
            no_relay: true,
            restricted: Some(config::RestrictionPreset::Sandbox.builtin("proj")),
            scopes: Default::default(),
            actions: Default::default(),
        };
        let baseline = permit(&token, 1);
        for scope in [
            Scope::Network,
            Scope::Write,
            Scope::Exec,
            Scope::Download,
            Scope::Upload,
        ] {
            token.scopes.insert(
                scope,
                Override {
                    locked: true,
                    until: Some(100),
                },
            );
            assert!(token.enabled(scope, 99));
            assert!(!token.enabled(scope, 100));
        }
        assert!(!permit(&token, 100).covers(&baseline));
        assert!(!token.permits("/v1/jobs/start", 100));
        assert!(!token.permits("/v1/fs/put", 100));
        token.scopes.clear();
        assert!(token.enabled(Scope::Exec, 499));
        assert!(!token.enabled(Scope::Exec, 500));
        assert!(!token.enabled(Scope::Download, 499));
    }
    fn token(preset: Option<config::RestrictionPreset>) -> TokenEntry {
        TokenEntry {
            sha256: "digest".into(),
            created: String::new(),
            expires: Some(500),
            no_relay: false,
            restricted: preset.map(|p| p.builtin("proj")),
            scopes: Default::default(),
            actions: Default::default(),
        }
    }
    fn set(token: &mut TokenEntry, scope: Scope, locked: bool, until: Option<u64>) {
        token.scopes.insert(scope, Override { locked, until });
    }

    #[test]
    fn running_work_survives_wider_access_only() {
        use config::RestrictionPreset::*;
        let mut narrow = token(Some(Sandbox));
        narrow.no_relay = true;
        set(&mut narrow, Scope::Network, true, None);
        set(&mut narrow, Scope::Write, true, None);
        let mut wide = narrow.clone();
        wide.no_relay = false;
        wide.expires = Some(900);
        set(&mut wide, Scope::Network, true, Some(100));
        set(&mut wide, Scope::Write, false, None);
        assert!(permit(&wide, 1).covers(&permit(&narrow, 1)));
        assert!(!permit(&narrow, 1).covers(&permit(&wide, 1)));
        // The temporary grant ends for work that started with it only.
        assert!(!permit(&wide, 100).covers(&permit(&wide, 1)));
        assert!(permit(&wide, 100).covers(&permit(&narrow, 1)));

        let full = permit(&token(None), 1);
        let strict = permit(&token(Some(Strict)), 1);
        assert!(full.covers(&strict) && !strict.covers(&full));
        for other in [Developer, Sandbox] {
            assert!(!permit(&token(Some(other)), 1).covers(&strict));
        }
        let mut changed = token(Some(Strict));
        changed.restricted.as_mut().unwrap().download = true;
        assert!(permit(&changed, 1).covers(&strict));
        changed.restricted.as_mut().unwrap().workspace = "other".into();
        assert!(!permit(&changed, 1).covers(&strict));
        let mut rotated = token(Some(Strict));
        rotated.sha256 = "new".into();
        assert!(!permit(&rotated, 1).covers(&strict));
    }

    #[test]
    fn bad_token_file_keeps_last_authorization_until_it_lapses() {
        let home = std::env::temp_dir().join(format!("acx-policy-{}", util::random_hex(6)));
        let now = util::unix_now();
        let mut entry = token(Some(config::RestrictionPreset::Sandbox));
        entry.expires = Some(now + 600);
        let save = |e: &TokenEntry| {
            let tokens = BTreeMap::from([("guest".to_string(), e.clone())]);
            config::save_tokens(&home, &config::Tokens { tokens }).unwrap();
        };
        let break_file = || fs::write(config::tokens_path(&home), "broken = [").unwrap();
        save(&entry);
        let held = permit(&entry, now);
        let mut monitor = Monitor::new(&home, "guest", Some(&held));
        let mut check = || {
            monitor.next = std::time::Instant::now();
            monitor.valid()
        };
        assert!(check());
        break_file();
        assert!(check());
        // A process that never saw a valid file relies on its own permit.
        assert!(Monitor::new(&home, "guest", Some(&held)).valid());
        for scope in [Scope::Exec, Scope::Write, Scope::Network] {
            let mut old = held.clone();
            old.scopes.insert(scope, now);
            assert!(!Monitor::new(&home, "guest", Some(&old)).valid());
        }
        set(&mut entry, Scope::Exec, true, None);
        save(&entry);
        assert!(!check());
        // A later bad edit must not revive access that was withdrawn.
        break_file();
        assert!(!check());
        fs::remove_file(config::tokens_path(&home)).unwrap();
        assert!(!check());
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn write_lock_needs_sandbox_or_exec_lock() {
        use config::RestrictionPreset::*;
        for (preset, ineffective) in [
            (Some(Strict), true),
            (Some(Developer), true),
            (Some(Sandbox), false),
            (None, false),
        ] {
            let mut t = token(preset);
            assert!(!t.write_lock_ineffective(1));
            set(&mut t, Scope::Write, true, None);
            assert_eq!(t.write_lock_ineffective(1), ineffective, "{preset:?}");
        }
        let mut t = token(Some(Strict));
        set(&mut t, Scope::Write, true, None);
        set(&mut t, Scope::Exec, true, None);
        assert!(!t.write_lock_ineffective(1));
        set(&mut t, Scope::Exec, true, Some(50));
        assert!(t.write_lock_ineffective(1));
        set(&mut t, Scope::Write, true, Some(60));
        assert!(!t.write_lock_ineffective(1));
        set(&mut t, Scope::Write, true, Some(40));
        assert!(t.write_lock_ineffective(1));
    }

    #[test]
    fn bounded_duration() {
        for v in ["90d", "2160h", "7776000s", "129600m"] {
            assert_eq!(duration(v), Ok(MAX_SECONDS));
        }
        for v in [
            "0",
            "0d",
            "90dd",
            "1hh",
            "-1h",
            "91d",
            "7776001s",
            "18446744073709551615d",
            "1.5d",
            "",
        ] {
            assert!(duration(v).is_err(), "{v}");
        }
        assert_eq!(duration("4"), Ok(14400));
    }
}
