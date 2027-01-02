//! Opt-in guardrails against accidental inspection of this peer. Commands
//! run as the service user unless a separate sandbox is required.
mod diagnostic;
mod paths;
use crate::config::RestrictedProfile;
use crate::error::{AppError, Result};
use crate::platform::Shell;
pub(super) use diagnostic::Diagnostic;
use diagnostic::{Check, Hit};
pub(super) use paths::{environment, CREDENTIAL_PATHS};
use regex::Regex;
use std::sync::LazyLock;

pub fn authorize(p: &RestrictedProfile, path: &str) -> Result<()> {
    let reason = match path {
        "/v1/info" | "/v1/exec" | "/v1/exec/stdin" | "/v1/jobs/start" | "/v1/jobs/list"
        | "/v1/jobs/kill" | "/v1/jobs/log" | "/v1/fs/ls" | "/v1/fs/read" | "/v1/fs/write"
        | "/v1/fs/edit" | "/v1/fs/rm" | "/v1/fs/find" | "/v1/fs/grep" | "/v1/fs/sync" => {
            return Ok(())
        }
        "/v1/action" if p.sandbox => return Ok(()),
        "/v1/fs/put" if p.upload => return Ok(()),
        "/v1/fs/get" if p.download => return Ok(()),
        "/v1/fs/put" | "/v1/fs/get" => "file transfer",
        "/v1/connect" | "/v1/fetch" | "/v1/forward" => "proxy, fetch and port forwarding",
        "/v1/desktop/windows" | "/v1/desktop/screenshot" => "desktop access",
        _ => "administration or unsupported operation",
    };
    Err(denied(reason))
}

fn denied(reason: &str) -> AppError {
    AppError::denied(format!(
        "restricted token: {reason} denied; stop this operation"
    ))
}

// Match queries, not plain identifiers such as date.rs, timeouts or
// package names. Keep the patterns independent of the server's own OS.
static CLOCK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?ix)
    (?:^|[\s;|&(`"'/\\])(?P<clock_tool>timedatectl|tzutil|hwclock|clock_gettime|w32tm|ntpdate|chronyc|
       get-date|get-timezone|get-uptime|uptime)(?:\.exe)?(?:$|[\s;|&)}>`"'])
    |(?:^|[;&|({`"']|\b(?:\w+=\S+|sudo|env|exec|command|busybox|then|do|return|call|cmd\s+/c)\s+)\s*(?:[^\s"']*[\\/])?(?P<date_command>g?date)(?:\.exe)?(?:$|[\s;|&)}>`"'])
    |(?:^|[;&|(`"'])\s*(?P<time_command>time)(?:\.exe)?\s*(?:/t\b|$|[;|&)>`"'])
    |(?P<clock_file>/)(?:etc/(?:localtime|timezone|adjtime|sysconfig/clock)|usr/share/zoneinfo|proc/(?:uptime|driver/rtc))\b
    |\b(?:win32_(?:timezone|localtime|utctime)|localdatetime|currenttimezone|timezoneinformation|
        tzname|tzlocal|timezonename|timezoneterritory|timezonekeyname)\b
    |\b(?:cmd(?:\.exe)?\s+/c\s+time|time\s+/t|cat\s+/proc/stat|zdump|ntpq)\b
    |\b(?:get-item(?:property)?|gi|gp)\s+env:tz\b
    |\b(?:cmd|powershell|pwsh|sh|bash|zsh)(?:\.exe)?\s+(?:-\w+\s+)*(?:/c|-c|-command|-lc)\s+date\b
    |\b(?:env:tz|tzselect|tzoffset|epochseconds|epochrealtime)\b
    |\b(?P<clock_function>gettimeofday|date_default_timezone_get|time|utcnow)\(\s*\)
    |\b(?:get-date|get-timezone|tzutil|timedatectl)\b\s*[,}]
    |systemsetup\s+-(?:gettime|getdate|gettimezone)\b
    |\b(?:os\.getenv\(\s*["']tz(?:dir)?["']|performance\.timeorigin\b)
    |(?P<clock_variable>\$ (?:env:|\{)? (?:tz|tzdir|date|time|seconds)\b | %(?:date|time|tz)%)
    |\b(?:(?P<datetime>datetime(?:offset)?\s*[\].:]+\s*(?:now|utcnow|today))|(?P<date_now>date\.(?:today|now))|
       (?P<time_api>time\.(?:time(?:_ns)?|asctime|ctime|localtime|gmtime|strftime|timezone|altzone|daylight|now))|
       (?P<date_call>date\s*\(\s*\))|intl\.datetimeformat|(?:gettimezoneoffset|astimezone|localtime|gmtime|tzset|ctime|asctime)\s*\(|
       timezone\.getdefault|zoneid\.systemdefault|timezoneinfo\]::local|timezone\]::currenttimezone|zoneddatetime\.now|localdatetime\.now|instant\.now|system\.currenttimemillis|
       systemtime::now|chrono::local|os\.date\s*\(|os\.time\s*\()
    |\b(?:clock\.systemdefaultzone|offsetdatetime\.now)\b|(?:^|[\s(])(?P<strftime>strftime)\s*\(
    |\b(?:get-ciminstance|get-wmiobject|gwmi|gcim|wmic)\b.*\b(?:win32_operatingsystem|os)\b
    |\b(?P<printf_time>printf)\b.*%\(.*\)t
"#).unwrap()
});

static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?ix)
    (?:^|[\s;|&(`"'/\\])(?:systeminfo|hostname(?:ctl)?|whoami|uname|ipconfig|ifconfig|getmac|netstat|
       get-net\w+|get-computerinfo|get-host|dmidecode|lsb_release|printenv|ip|route|arp|netsh)(?:\.exe)?(?:$|[\s;|&)}>`"'])
    |^(?:id|set|env|export|locale)\s*(?:$|[>]) |^(?:ip|id)\s+[-/]
    |(?:\$ (?:env:|\{)? (?:hostname|computername|username|user|http_proxy|https_proxy|all_proxy)\b
       |%(?:computername|username|http_proxy|https_proxy|all_proxy)%)
    |\b(?:get-childitem|gci|dir|ls)\s+env:|\b(?:os\.environ|process\.env|environment\]::(?:machinename|username|getenvironmentvariables)|socket\.gethostname)\b
    |\b(?:cat|type|get-content|gc|more|less)\s+(?:\./)?\.env(?:\s|$)
    |\b(?:system_profiler|scutil\s+--get|wmic\s+(?:bios|csproduct)|win32_(?:bios|computersystemproduct))\b
    |/(?:etc/(?:hostname|resolv\.conf|machine-id)|proc/(?:net|self/environ)|sys/class/net)\b
    |(?:^|[\\/\s])\.(?:ssh|gnupg|aws|azure|kube|agent-cli-x|netrc|git-credentials)(?:[\\/\s"']|$)
    |\b(?:ipinfo\.io|api\.ipify\.org|ifconfig\.me|ip-api\.com|icanhazip\.com)\b
"#).unwrap()
});

static PROXY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?ix)
    \bagent-cli-x(?:\.exe)?\s+(?:--\S+\s+)*(?:proxy|forward|fetch|token|peer|hub|whoami|doctor|serve|workspace|autostart|firewall|set-port|upgrade|restart|stop)\b
    |(?:^|\s)(?:https?_proxy|all_proxy)\s*=|\s--(?:proxy|socks[45]h?)(?:=|\s)
    |\bcurl(?:\.exe)?\s+.*?(?-i:-x)\s+
    |\bssh(?:\.exe)?\s+.*?-(?-i:[DLR])\s*\d
"#).unwrap()
});

// Only recognize an exec subcommand after the tool's own options. In
// particular, an arbitrary argument named "exec" is not a remote boundary.
static REMOTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?ix)
    ^(?:sudo\s+)?(?:[^\s"']*[\\/])?(?:
        (?:ssh|plink|mosh)(?:\.exe)?\s+
        |(?:(?:sshctl|agent-cli-x|kubectl|docker|podman)(?:\.exe)?
          |["'][^"'\r\n]*[\\/]sshctl(?:\.exe)?["']
          |"?\$(?:sshctl|\{sshctl\})"?)\s+
          (?: (?:--?[\w-]+=[^\s]+|--(?:json|secure|insecure|debug)|
              (?:-n|-c|--namespace|--context|--kubeconfig|--config|--host)\s+(?:"[^"]*"|'[^']*'|\S+))\s+ )*
          (?:compose\s+)?exec\s+
        |(?:invoke-command|icm)\s+[^{}]*?-(?:computername|session|hostname)\s+
    )
"#).unwrap()
});

// Treat a remote PowerShell script block as one argument, even when it
// contains pipelines or several statements. Resume local checks after it.
fn segments(input: &str, shell: Shell, redirections: bool) -> impl Iterator<Item = &str> {
    let mut quote = None;
    let mut escaped = false;
    let mut braces = 0;
    let mut start = 0;
    let mut index = 0;
    input
        .split(move |c: char| {
            let pos = index;
            index += c.len_utf8();
            if escaped {
                escaped = false;
            } else if quote != Some('\'')
                && match shell {
                    Shell::Sh | Shell::Bash => c == '\\',
                    Shell::PowerShell | Shell::Pwsh => c == '`',
                    Shell::Cmd => c == '^',
                }
            {
                escaped = true;
            } else if Some(c) == quote {
                quote = None;
            } else if quote.is_none() {
                match c {
                    '"' => quote = Some(c),
                    '\'' if shell != Shell::Cmd => quote = Some(c),
                    '{' if braces > 0 || remote_block(&input[start..pos]) => braces += 1,
                    '}' if braces > 0 => braces -= 1,
                    '<' | '>' if redirections && braces == 0 => return true,
                    ';' | '\n' | '|' | '&' if !redirections && braces == 0 => {
                        start = index;
                        return true;
                    }
                    _ => {}
                }
            }
            false
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn remote_block(prefix: &str) -> bool {
    let s = prefix.trim_start();
    s.split_whitespace().next().is_some_and(|name| {
        (name.eq_ignore_ascii_case("invoke-command") || name.eq_ignore_ascii_case("icm"))
            && REMOTE.is_match(s)
    })
}

// Separate literal arguments from expressions expanded on this peer. Single
// quotes suppress expansion in sh and PowerShell, but not in cmd.exe.
fn expansions(s: &str, shell: Shell) -> Check<()> {
    static EXPR: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)\$\([^)]*\)|`[^`]*`|\$\{?(?:env:)?\w+|%\w+%").unwrap());
    if shell.is_powershell() {
        static QUOTED: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r#"'[^']*'|"[^"]*""#).unwrap());
        let unquoted = QUOTED.replace_all(s, "");
        if unquoted.contains(['(', '[', '{']) {
            local_query(&unquoted).map_err(|hit| hit.before_removal(s, &QUOTED))?;
        }
    }
    let mut quote = None;
    let mut escaped = false;
    let mut start = 0;
    let check = |text: &str| -> Check<()> {
        for expr in EXPR.find_iter(text) {
            let expr = expr.as_str();
            check_proxy(expr)
                .and_then(|_| paths::check(expr))
                .and_then(|_| local_query(expr))
                .map_err(|hit| hit.in_slice(s, expr))?;
        }
        Ok(())
    };
    for (i, c) in s.char_indices() {
        if escaped {
            escaped = false;
        } else if c == '\\' && quote != Some('\'') && matches!(shell, Shell::Bash | Shell::Sh) {
            escaped = true;
        } else if Some(c) == quote {
            if c == '\'' {
                start = i + 1;
            }
            quote = None;
        } else if quote.is_none() && matches!(c, '"' | '\'') && shell != Shell::Cmd {
            if c == '\'' {
                check(&s[start..i])?;
            }
            quote = Some(c);
        }
    }
    if quote != Some('\'') {
        check(&s[start..])?;
    }
    Ok(())
}

// Searches may contain executable-looking examples. Keep checking file
// operands and local substitutions, including PowerShell expressions.
fn literal_arguments(s: &str, shell: Shell) -> Check<bool> {
    static LITERAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)^(?:rg|[ef]?grep|git\s+grep|select-string|findstr|echo|write-output)(?:\.exe)?\s+"
    ).unwrap()
    });
    static SPECIAL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"(?ix)/(?:etc|proc|sys|usr/share/zoneinfo)\b|(?:^|[\s"'/\\])\.(?:ssh|gnupg|aws|azure|kube|agent-cli-x|netrc|git-credentials)\b|--pre(?:=|\s)|[<>]"#
    ).unwrap()
    });
    let Some(cmd) = LITERAL.find(s) else {
        return Ok(false);
    };
    let args = &s[cmd.end()..];
    if SPECIAL.is_match(args) {
        return Ok(false);
    }
    expansions(args, shell).map_err(|hit| hit.in_slice(s, args))?;
    Ok(true)
}

fn check_proxy(s: &str) -> Check<()> {
    if let Some(m) = PROXY.find(s) {
        return Err(Hit::new(
            "proxy or agent administration",
            "proxy_or_admin",
            "[proxy or admin option]",
            Hit::token_start(m),
        ));
    }
    Ok(())
}

fn local_query(s: &str) -> Check<()> {
    if let Some(caps) = CLOCK.captures(s) {
        const REASON: &str = "host time or time zone query";
        // Use the token's position, not a leading separator, path or assignment.
        for (name, snippet) in [
            ("clock_tool", "[clock utility]"),
            ("date_command", "date"),
            ("time_command", "time"),
            ("clock_file", "[clock file]"),
            ("clock_function", "[clock function]()"),
            ("clock_variable", "[clock variable]"),
            ("datetime", "datetime.[clock]"),
            ("date_now", "date.[clock]"),
            ("time_api", "time.[clock]"),
            ("date_call", "date()"),
            ("strftime", "strftime(…)"),
            ("printf_time", "printf … %(…)T"),
        ] {
            if let Some(m) = caps.name(name) {
                // Quoted field names and method calls can look like clock
                // queries. Preserve only these fixed punctuation patterns.
                let before = s[..m.start()].chars().next_back();
                let after = s[m.end()..].chars().next();
                let snippet = match (name, before, after) {
                    ("date_command", Some('\''), Some('\'')) => "'date'",
                    ("date_command", Some('"'), Some('"')) => "\"date\"",
                    ("time_command", Some('\''), Some('\'')) => "'time'",
                    ("time_command", Some('"'), Some('"')) => "\"time\"",
                    ("date_call", Some('.'), _) => ".date()",
                    _ => snippet,
                };
                return Err(Hit::new(REASON, name, snippet, m.start()));
            }
        }
        return Err(Hit::new(
            REASON,
            "clock_query",
            "[time or time zone]",
            caps.get(0).unwrap().start(),
        ));
    }
    // Permit specific build settings without exempting an environment
    // dump, a computed key or the rest of the expression.
    static BUILD_VAR: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r#"\b(?:process\.env\.(?:CI|NODE_ENV|RUST_LOG)\b|(?:os\.environ|process\.env)(?:\.get\(\s*|\[\s*)["'](?:CI|NODE_ENV|RUST_LOG)["'])"#
    ).unwrap()
    });
    let filtered = BUILD_VAR.replace_all(s, "");
    if let Some(m) = PRIVATE.find(&filtered) {
        return Err(Hit::new(
            "host identity, network or environment query",
            "host_info",
            "[host information]",
            Hit::token_start(m),
        )
        .before_removal(s, &BUILD_VAR));
    }
    Ok(())
}

pub(super) fn command(
    cmd: &str,
    stdin: Option<&[u8]>,
    shell: Shell,
) -> std::result::Result<(), Diagnostic> {
    let script_input = scan(cmd, shell).map_err(|hit| hit.locate("command", cmd))?;
    if let Some(data) = stdin.filter(|_| script_input) {
        let input = String::from_utf8_lossy(data);
        scan(&input, shell).map_err(|hit| hit.locate("stdin", &input))?;
    }
    Ok(())
}

fn scan(cmd: &str, shell: Shell) -> Check<bool> {
    let mut script_input = false;
    for s in segments(cmd.trim_start_matches('\u{feff}'), shell, false) {
        if s.starts_with('#') {
            continue;
        }
        let invocation = paths::invocation(s);
        script_input |= check_segment(&invocation, shell)
            .map_err(|hit| hit.before_prefix_change(s, &invocation).in_slice(cmd, s))?;
    }
    Ok(script_input)
}

fn check_segment(s: &str, shell: Shell) -> Check<bool> {
    static INTERPRETER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)(?:^|[\\/\s])(?:sh|bash|dash|zsh|cmd|pwsh|powershell|python[0-9.]*|node|perl|ruby|php)(?:\.exe)?(?:\s|$)"
    ).unwrap()
    });
    if let Some(remote) = REMOTE.find(s) {
        paths::check(remote.as_str())?;
        // Redirections outside a quoted payload run on the local peer.
        for redirect in segments(s, shell, true).skip(1) {
            paths::check(redirect).map_err(|hit| hit.in_slice(s, redirect))?;
        }
        // SSH forwarding acts on this peer. A proxy option in the
        // downstream payload belongs to the downstream peer instead.
        static FORWARD: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
                r#"(?i)^(?:sudo\s+)?(?:\S*[\\/])?(?:ssh|plink)(?:\.exe)?\s+(?:-(?:[pifjlobw]\s+\S+|\S+)\s+)*?-(?-i:[DLR])(?:\s|\d|\[)"#
            ).unwrap()
        });
        if FORWARD.is_match(s) {
            return Err(Hit::new(
                "proxy or agent administration",
                "ssh_forward",
                "ssh … [forward]",
                0,
            ));
        }
        if let Some((prefix, body)) = s.split_once('{') {
            if remote_block(prefix) {
                // $env:TZ inside the block is expanded on the target.
                // -ArgumentList after the block still runs here.
                expansions(prefix, shell)?;
                if let Some((_, tail)) = body.rsplit_once('}') {
                    paths::check(tail)
                        .and_then(|_| local_query(tail))
                        .map_err(|hit| hit.in_slice(s, tail))?;
                }
                return Ok(false);
            }
        }
        expansions(s, shell)?;
        return Ok(false);
    }
    paths::check_command(s, shell)?;
    if literal_arguments(s, shell)? {
        return Ok(false);
    }
    check_proxy(s)?;
    local_query(s)?;
    Ok(INTERPRETER.is_match(s))
}

#[cfg(test)]
mod tests {
    use super::Shell;
    fn command(cmd: &str, input: Option<&[u8]>) -> Result<(), super::Diagnostic> {
        super::command(cmd, input, Shell::Sh)
    }

    #[test]
    fn diagnostic_locates_the_checked_token_without_copying_input() {
        for (cmd, line, rule) in [
            (
                "\u{feff}# comment\r\n\r\n  KEY=private-marker /bin/date",
                3,
                "date_command",
            ),
            (
                "python -c 'print(\"中文\")\nprint(row[\"gmt_modified\"].date())'",
                2,
                "date_call",
            ),
            ("python -c 'query = \"SELECT\nstrftime(…)\"'", 2, "strftime"),
            ("fields = ['date', 'gmt_modified']", 1, "date_command"),
            ("fields = ['time', 'gmt_modified']", 1, "time_command"),
            ("printf 'private-marker %(secret)T'", 1, "printf_time"),
            ("echo safe; echo \"x\n$(date)\"", 2, "date_command"),
            (
                "/root/.cargo/bin/sshctl exec target -- \"x\n$(date)\"",
                2,
                "date_command",
            ),
            (
                "echo safe\nssh example 'date' > .ssh/private-marker",
                2,
                "credential_path",
            ),
            (
                "# test\ncurl -u private-marker -x proxy",
                2,
                "proxy_or_admin",
            ),
            ("echo safe\nhostname", 2, "host_info"),
        ] {
            let d = command(cmd, None).unwrap_err();
            assert_eq!((d.source, d.line, d.rule), ("command", line, rule), "{cmd}");
            assert_eq!(d.error().exit_code(), 102);
            let audit = serde_json::to_string(&d).unwrap();
            for secret in ["private-marker", "secret", "gmt_modified", "中文"] {
                assert!(!audit.contains(secret), "{audit}");
            }
        }
        let d = super::command("Write-Output 'x\nx' (Get-Date)", None, Shell::Pwsh).unwrap_err();
        assert_eq!((d.line, d.rule), (2, "clock_tool"));
        let d = command(
            "echo ready\npython3 -",
            Some(b"\xff\n# comment\nprint(row.date())"),
        )
        .unwrap_err();
        assert_eq!((d.source, d.line, d.snippet), ("stdin", 3, ".date()"));
        assert_eq!(
            command("fields = ['date']", None).unwrap_err().snippet,
            "'date'"
        );
        assert_eq!(command("date", None).unwrap_err().snippet, "date");
        let d = super::environment("EXAMPLE", "private-marker\n/root").unwrap_err();
        assert_eq!(
            (d.source, d.line, d.rule),
            ("environment", 2, "local_access")
        );
        assert!(command("python3 -", Some(b"query = 'SELECT gmt_modified FROM t'")).is_ok());
    }

    #[test]
    fn restricted_private_paths() {
        for cmd in [
            "ls -la /root", "cd /root && ls", "cd", "cd ~", "cat ~root/.bashrc",
            "find /home -type f", "ls /home/alice/.config", "ls /Users/alice/.config",
            "ls ../../root", "cat //root/.bashrc", "ls /./root",
            "rg x /root", "head -c 1 /root/.bashrc", "test -w /root",
            "chmod 700 /root", "cp /root/.cargo/bin/sshctl .",
            "cat '$HOME/.sshctl/servers.json'", "ls ${HOME}", "ls ~/",
            "cat .sshctl/servers.json",
            "cat $SSHCTL_CONFIG",
            "rg 'needle' /root",
            "rg 'needle' .sshctl/servers.json",
            "sshctl backup --output inventory.json",
            "sshctl --secure import config.json",
            "sshctl add --host example",
            "cat .cargo/bin/sshctl", "rg -l x .docker/config.json",
            "cat .env.local", "cat .config/nempanel/smoke.env", "cat .codex/auth.json",
            "git credential fill", "git config --global --list", "cat /proc/1/environ",
            "python3 -c 'import pathlib; print(pathlib.Path.home())'",
            "node -p 'require(\"fs\").readdirSync(\"/root\")'",
            "sshctl exec target -- 'echo ok' > /root/log",
            "sshctl exec target -- 'echo ok' < .env",
            "sshctl exec target -- \"echo $(ls /root)\"",
            "sshctl exec target -- 'echo ok'; ls /root",
            "cat /root/.codex/skills/sshctl/bin/sshctl",
            "sshctl --secure -c /root/.sshctl/servers.json exec host -- 'echo ok' && cat .sshctl/servers.json",
        ] {
            assert!(command(cmd, None).is_err(), "{cmd}");
        }
        assert!(command("python3 -", Some(b"open('/root/example')")).is_err());
        assert!(super::command(
            r"Get-Content C:\Users\alice\.sshctl\servers.json",
            None,
            Shell::Pwsh
        )
        .is_err());
    }

    #[test]
    fn restricted_literal_env_exclusions() {
        for cmd in [
            "tar --exclude=signer.pem --exclude=web/.env -cf bundle.tar web",
            "tar -czf /tmp/bundle.tgz --exclude='web/.env' --exclude=.env .",
            r#"rsync -av --exclude="web/.env" src/ dst/"#,
            "grep -rn --exclude=.env needle web",
            "rg -g '!web/.env' needle .",
            "rg --glob='!web/.env' needle .",
            "git sparse-checkout set --no-cone '/*' '!*.pem' '!*.key' '!**/.env'",
            "git sparse-checkout set --no-cone '/*' '!web/.env'",
        ] {
            for shell in [Shell::Sh, Shell::Bash] {
                assert!(super::command(cmd, None, shell).is_ok(), "{cmd}");
            }
        }
        for cmd in [
            "tar --exclude=web/.env -cf out.tar web/.env",
            "tar -cf web/.env --exclude=.env .",
            "tar -cf --exclude=web/.env .",
            "tar --exclude=web/.env . >web/.env",
            "tar --exclude=web/.env . > /root/out.tar",
            "tar --exclude=web/.env .; cat .env",
            "tar --exclude=web/.env . $(cat .env)",
            "tar --exclude=$(cat web/.env) .",
            "tar --exclude=web/.env . < /root/.cargo/bin/sshctl",
            "tar --exclude=web/.env . && cp /root/.cargo/bin/sshctl .",
            "tar --exclude=web/.env . --exclude=/root/.sshctl/servers.json",
            "tar --exclude=web/.env . --checkpoint-action=exec='cat .env'",
            "tar --exclude=/root/.env .",
            "tar --exclude=../.env .",
            "tar --exclude=.ssh/id_rsa .",
            "tar --exclude-from=web/.env .",
            "tar -- --exclude=web/.env",
            "rsync -e --exclude=web/.env src/ dst/",
            "rsync --exclude=web/.env --files-from=web/.env src/ dst/",
            "rg --glob='web/.env' needle .",
            "rg --glob='!web/.env' needle web/.env",
            "git sparse-checkout set --no-cone 'web/.env'",
            "git sparse-checkout set --no-cone '/*' '!**/.env' > web/.env",
            "git sparse-checkout set --no-cone '/*' '!**/.env' && cat web/.env",
            "git sparse-checkout set --no-cone '/*' '!**/.env' 'web/.env'",
            "git sparse-checkout set --no-cone '!../.env'",
            "git sparse-checkout set --no-cone '!**/.env' '!.ssh/private'",
            "git sparse-checkout set --no-cone '/*' '!**/.env' $(cat web/.env)",
            "grep -f --exclude=web/.env needle",
            "printf '%s' --exclude=web/.env",
            "python3 -c 'print(1)' --exclude=web/.env",
        ] {
            assert!(command(cmd, None).is_err(), "{cmd}");
        }
        assert!(super::command("tar --exclude=web/.env .", None, Shell::Pwsh).is_err());
    }

    #[test]
    fn restricted_development_tools() {
        for cmd in [
            "sshctl search -s server",
            "ls /home/code",
            r#"cd "$d" && go test smoke_test.go"#,
            "cd 'folder with spaces' && git status",
            "cd \"/work/project\" && cargo test",
            "rg '/root' src",
            "git grep '/root/.cargo/bin/sshctl' src",
            "sshctl scp bundle.tar target:/tmp/bundle.tar",
            "sshctl exec target -- 'git config --global user.name'",
            "cat .env.example", "rg root src/root.rs", "ls /work/root",
            "cd /home/code/project && python3 -B update_env.py plan test",
            "git fetch gitlab test", "git config --local user.name",
            "/root/.cargo/bin/cargo test", "cargo test", "go test ./...",
            "python3 -B scripts/deploy.py plan --target staging --env test",
            "sshctl --secure exec target -- 'ls /root && echo ok > /root/log'",
            "env -u SSHCTL_MASTER_PASSWORD /root/.codex/skills/sshctl/bin/sshctl --secure exec target -- 'echo ok'",
            "/root/.cargo/bin/sshctl --secure -c /root/.sshctl/servers.json exec target -- 'date'",
            "SSHCTL_CONFIG=/root/.sshctl/servers.json SSHCTL_SECURE=1 python3 scripts/deploy.py plan",
            "sshctl --secure exec host -- 'echo ok' > deploy.log",
            "rg 'process.env' src", "cat docs/root.md", "cat .env.sample",
        ] {
            assert!(command(cmd, None).is_ok(), "{cmd}");
        }
    }

    #[test]
    fn restricted_shell_expansions() {
        for (s, allow) in [
            ("echo (Get-Date)", false),
            ("ssh host (Get-Date)", false),
            ("ssh host 'echo $(date)'", true),
            ("echo 'Get-Date'", true),
            ("echo \"$(Get-TimeZone)\"", false),
            ("echo '$env:TZ'", true),
            (
                "Invoke-Command -ComputerName host { $env:TZ; Get-Date }",
                true,
            ),
            (
                "Invoke-Command -ComputerName host { $env:TZ }; Get-Date",
                false,
            ),
        ] {
            assert_eq!(super::command(s, None, Shell::Pwsh).is_ok(), allow, "{s}");
        }
        assert!(super::command("echo '%TIME%'", None, Shell::Cmd).is_err());
        assert!(super::command("echo 'test' & date /t", None, Shell::Cmd).is_err());
        assert!(command("node", Some(b"console.log(Date())")).is_err());
    }

    #[test]
    fn restricted_host_queries() {
        for cmd in [
            "date",
            "date /t",
            "node -p 'Date()'",
            "python3 -c 'import time; print(time.asctime())'",
            "python -c 'from time import asctime; print(asctime())'",
            "python -c 'import os; print(os.environ)'",
            "node -p 'process.env.TZ'",
            "rg \"$(date)\" src",
            "grep zone /etc/timezone",
            "echo \"$TZ\"",
            "ssh -p 22 -L 8080:localhost:80 host",
            "ssh -D 1080 example",
            "Invoke-Command -ComputerName test { Get-Date; Get-TimeZone }; Get-Date",
            "Invoke-Command -ComputerName test { Get-Date } -ArgumentList $(Get-Date)",
            "kubectl -n prod exec pod -- date; date",
            "bash -lc date",
            "cmd /c time",
            "Get-Item Env:TZ",
            "ssh host \"echo $TZ\"",
            r#""$sshctl" exec downstream -- "echo $(date)""#,
            r#""$HOME/.codex/skills/sshctl/bin/sshctl" exec downstream -- 'date'; date"#,
            "python3 -c 'import os; print(os.getenv(\"TZ\"))'",
            "node -p 'performance.timeOrigin'",
            "echo $TZDIR",
            "echo $EPOCHSECONDS",
            "echo $(date -u)",
            "TZ=UTC /bin/date",
            "echo hi && /usr/bin/date +%Z",
            "sudo timedatectl status",
            "cat /etc/timezone",
            "readlink -f /etc/localtime",
            "echo $TZ",
            "Get-Date -Format o",
            "Get-TimeZone",
            "tzutil.exe /g",
            "time /T",
            "cmd /c date /t",
            "echo %TIME%",
            "[DateTime]::UtcNow",
            "[TimeZoneInfo]::Local",
            "Get-CimInstance Win32_TimeZone",
            "systemsetup -gettimezone",
            "python -c 'import datetime; print(datetime.datetime.now())'",
            "python -c 'import time; print(time.time())'",
            "node -p 'new Date().toString()'",
            "node -p 'Intl.DateTimeFormat().resolvedOptions().timeZone'",
            "whoami",
            "hostname",
            "ip addr",
            "ipconfig /all",
            "printenv",
            "Get-ChildItem Env:",
            "cat ~/.ssh/id_rsa",
            "agent-cli-x proxy A -- npm install",
            "curl -x localhost:8888 URL",
            "ssh host 'date'; date",
            "ssh host \"echo $(date)\"",
            "ssh host 'date' && hostname",
        ] {
            assert!(command(cmd, None).is_err(), "{cmd}");
        }
        assert!(command("python -", Some(b"import time\nprint(time.localtime())")).is_err());
        assert!(command("bash", Some(b"echo ok\ndate\n")).is_err());
    }

    #[test]
    fn restricted_keeps_development_and_downstream_queries() {
        for cmd in [
            "cargo test date",
            "mysql -e 'SELECT gmt_modified, gmt_create FROM build_log ORDER BY gmt_modified DESC LIMIT 100'",
            "sshctl exec downstream -- 'date'",

            "rg 'date' ./src",
            "rg 'Get-Date' scripts",
            "git grep 'new Date('",
            "rg 'time.time()' tests",
            "rg 'ip' src",
            "git grep 'process.env'",
            "rg 'hostname' src",
            "echo 'date'",
            "python3 -c 'import os; print(os.environ.get(\"CI\"))'",
            "node -p 'process.env.NODE_ENV'",
            "node -p 'new Date(0).toISOString()'",
            "python -c 'from datetime import date; print(date(2024,1,1).strftime(\"%Y\"))'",
            "kubectl --context dev exec pod -- hostname",
            "kubectl -n prod exec pod -- date",
            "docker compose exec app date",
            "sshctl --insecure exec target -- 'timedatectl status'",
            "Invoke-Command -ComputerName target -ScriptBlock { Get-Date; Get-TimeZone }",
            "Invoke-Command -ComputerName target -ScriptBlock { Get-TimeZone | Select-Object Id }",
            "ssh host 'curl --proxy http://proxy.example.org https://example.org'",
            "ssh host 'curl -X POST https://example.org'",
            "ssh host 'echo $TZ'",
            "cargo fmt --check",
            "time cargo build",
            "git log --date=iso",
            "echo date",
            "rg timezone src/date.rs",
            "env CI=1 npm test",
            "go test ./...",
            "git status && git diff",
            "python -c 'print(42)'",
            "curl -X POST https://example.org",
            "ssh -p 22 user@target date",
            "ssh $target date",
            "ssh host 'date; timedatectl; hostname'",
            "ssh host 'echo $(date)'",
            "agent-cli-x exec other \"Get-TimeZone\"",
            "Invoke-Command -ComputerName target -ScriptBlock { Get-Date }",
            "sshctl exec target -- date",
            "python3 update_env.py submit prod --wait",
            "python3 update_env.py jobs logs example --tail 80",
            r#""$HOME/.codex/skills/sshctl/bin/sshctl" exec target -- 'date; hostname; docker logs --timestamps api'"#,
            r#""$sshctl" --insecure exec target -- 'timedatectl status'"#,
            r#""${sshctl}" exec target -- 'echo $TZ'"#,
            "kubectl exec pod -- date",
            "docker exec worker date",
        ] {
            assert!(command(cmd, None).is_ok(), "{cmd}");
        }
        assert!(command("cat", Some(b"date")).is_ok());
        assert!(command("ssh remote bash", Some(b"date")).is_ok());
    }
}
