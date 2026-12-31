//! Opt-in guardrails against accidental inspection of this peer. Commands
//! still run as the service user. This is deliberately not a shell sandbox.
use crate::config::RestrictedProfile;
use crate::error::{AppError, Result};
use regex::Regex;
use std::sync::LazyLock;

pub fn authorize(p: &RestrictedProfile, path: &str) -> Result<()> {
    let reason = match path {
        "/v1/info" | "/v1/exec" | "/v1/exec/stdin" | "/v1/jobs/start" | "/v1/jobs/list"
        | "/v1/jobs/kill" | "/v1/jobs/log" | "/v1/fs/ls" | "/v1/fs/read" | "/v1/fs/write"
        | "/v1/fs/edit" | "/v1/fs/rm" | "/v1/fs/find" | "/v1/fs/grep" | "/v1/fs/sync" => {
            return Ok(())
        }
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
    (?:^|[\s;|&(`"'/\\])(?:timedatectl|tzutil|hwclock|clock_gettime|w32tm|ntpdate|chronyc|
       get-date|get-timezone|get-uptime|uptime)(?:\.exe)?(?:$|[\s;|&)}>`"'])
    |(?:^|[;&|({`"']|\b(?:\w+=\S+|sudo|env|exec|command|busybox|then|do|return|call|cmd\s+/c)\s+)\s*(?:[^\s"']*[\\/])?g?date(?:\.exe)?(?:$|[\s;|&)}>`"'])
    |(?:^|[;&|(`"'])\s*time(?:\.exe)?\s*(?:/t\b|$|[;|&)>`"'])
    |/(?:etc/(?:localtime|timezone|adjtime|sysconfig/clock)|usr/share/zoneinfo|proc/(?:uptime|driver/rtc))\b
    |\b(?:win32_(?:timezone|localtime|utctime)|localdatetime|currenttimezone|timezoneinformation|
        tzname|tzlocal|timezonename|timezoneterritory|timezonekeyname)\b
    |\b(?:cmd(?:\.exe)?\s+/c\s+time|time\s+/t|cat\s+/proc/stat|zdump|ntpq)\b
    |\b(?:get-item(?:property)?|gi|gp)\s+env:tz\b
    |\b(?:cmd|powershell|pwsh|sh|bash|zsh)(?:\.exe)?\s+(?:-\w+\s+)*(?:/c|-c|-command|-lc)\s+date\b
    |\b(?:env:tz|tzselect|tzoffset|epochseconds|epochrealtime)\b
    |\b(?:gettimeofday|date_default_timezone_get|time)\(\s*\)
    |\b(?:get-date|get-timezone|tzutil|timedatectl)\b\s*[,}]
    |systemsetup\s+-(?:gettime|getdate|gettimezone)\b
    |(?:\$ (?:env:|\{)? (?:tz|date|time|seconds)\b | %(?:date|time|tz)%)
    |\b(?:datetime(?:offset)?\s*[\].:]+\s*(?:now|utcnow|today)|date\.(?:today|now)|
       time\.(?:time(?:_ns)?|ctime|localtime|gmtime|strftime|timezone|altzone|daylight|now)|
       new\s+date\s*\(|intl\.datetimeformat|(?:gettimezoneoffset|astimezone|localtime|gmtime|tzset|ctime|strftime)\s*\(|
       timezone\.getdefault|zoneid\.systemdefault|timezoneinfo\]::local|timezone\]::currenttimezone|zoneddatetime\.now|localdatetime\.now|instant\.now|system\.currenttimemillis|
       systemtime::now|chrono::local|os\.date\s*\(|os\.time\s*\()
    |\b(?:get-ciminstance|get-wmiobject|gwmi|gcim|wmic)\b.*\b(?:win32_operatingsystem|os)\b
    |\bprintf\b.*%\(.*\)t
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
    |\bcurl(?:\.exe)?\s+.*?(?-i:-x)\s+|\bssh(?:\.exe)?\s+.*?-[dlr]\s*\d
"#).unwrap()
});

static REMOTE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?ix)
    ^(?:sudo\s+)?(?:[^\s"']*[\\/])?(?:
        (?:ssh|plink|mosh|sshctl\s+exec)(?:\.exe)?\s+
        |agent-cli-x(?:\.exe)?\s+(?:--json\s+)?exec\s+
        |(?:invoke-command|icm)\s+.*?-(?:computername|session|hostname)\s+
        |(?:kubectl|docker|podman)\s+exec\s+
    )
"#,
    )
    .unwrap()
});

/// Split shell lists without treating separators in a quoted downstream
/// command as a new local command. Preserve quotes for the query matchers.
fn segments(input: &str) -> impl Iterator<Item = &str> {
    let mut quote = None;
    let mut escaped = false;
    input
        .split(move |c: char| {
            if escaped {
                escaped = false;
            } else if c == '\\' && quote != Some('\'') {
                escaped = true;
            } else if Some(c) == quote {
                quote = None;
            } else if quote.is_none() {
                if matches!(c, '"' | '\'') {
                    quote = Some(c);
                } else {
                    return matches!(c, ';' | '\n' | '|' | '&');
                }
            }
            false
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn local_query(s: &str) -> Result<()> {
    if CLOCK.is_match(s) {
        return Err(denied("host time or time zone query"));
    }
    if PRIVATE.is_match(s) {
        return Err(denied("host identity, network or environment query"));
    }
    Ok(())
}

pub fn command(cmd: &str, stdin: Option<&[u8]>) -> Result<()> {
    static INTERPRETER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
        r"(?i)(?:^|[\\/\s])(?:sh|bash|dash|zsh|cmd|pwsh|powershell|python[0-9.]*|node|perl|ruby|php)(?:\.exe)?(?:\s|$)"
    ).unwrap()
    });
    let mut script_input = false;
    for s in segments(cmd.trim_start_matches('\u{feff}')) {
        if s.starts_with('#') {
            continue;
        }
        if PROXY.is_match(s) {
            return Err(denied("proxy or agent administration"));
        }
        if REMOTE.is_match(s) {
            // Check only local expansions here. A host supplied as $target
            // should not make the downstream command a local query.
            static EXPANSION: LazyLock<Regex> = LazyLock::new(|| {
                Regex::new(r"(?i)\$\([^)]*\)|`[^`]*`|\$\{?(?:env:)?\w+|%\w+%").unwrap()
            });
            for part in s.split('\'').step_by(2) {
                for expression in EXPANSION.find_iter(part) {
                    local_query(expression.as_str())?;
                }
            }
            continue;
        }
        script_input |= INTERPRETER.is_match(s);
        local_query(s)?;
    }
    if let Some(data) = stdin.filter(|_| script_input) {
        command(&String::from_utf8_lossy(data), None)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricted_host_queries() {
        for cmd in [
            "date",
            "date /t",
            "bash -lc date",
            "cmd /c time",
            "Get-Item Env:TZ",
            "ssh host \"echo $TZ\"",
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
            "kubectl exec pod -- date",
            "docker exec worker date",
        ] {
            assert!(command(cmd, None).is_ok(), "{cmd}");
        }
        assert!(command("cat", Some(b"date")).is_ok());
        assert!(command("ssh remote bash", Some(b"date")).is_ok());
    }
}
