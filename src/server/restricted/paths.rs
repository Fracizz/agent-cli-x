//! Heuristics for direct local path operands. The OS sandbox is still required
//! to isolate arbitrary programs, generated paths and pre-existing scripts.
use super::{denied, Result};
use regex::Regex;
use std::{borrow::Cow, sync::LazyLock};

// Match both workspace-relative file API paths and shell operands. Keep
// project templates (.env.example), build caches and skill docs available.
pub(in crate::server) const CREDENTIAL_PATHS: &[&str] = &[
    ".ssh",
    ".sshctl",
    ".cargo/bin/sshctl",
    ".codex/skills/sshctl/bin/sshctl",
    ".codex/skills/sshctl/bin/sshctl-linux-amd64",
    ".gnupg",
    ".aws",
    ".azure",
    ".kube",
    ".config/gcloud",
    ".agent-cli-x",
    ".env",
    ".env.local",
    ".env.prod",
    ".env.staging",
    ".env.production",
    ".env.production.local",
    ".env.development.local",
    ".env.test.local",
    ".netrc",
    ".git-credentials",
    ".config/git/credentials",
    ".config/gh/hosts.yml",
    ".config/glab-cli/config.yml",
    ".config/nempanel/smoke.env",
    ".config/nempanel/smoke-default.env",
    ".docker/config.json",
    ".cargo/credentials",
    ".cargo/credentials.toml",
    ".npmrc",
    ".pypirc",
    ".codex/auth.json",
    ".bashrc",
    ".profile",
    ".zshrc",
    ".bash_history",
    ".zsh_history",
    ".python_history",
    ".mozilla",
    "User Data",
];

// Exempt the executable in command position only. A file operand referring
// to the same wrapper must remain private. Keep the rest of the line intact
// for remote payload detection, substitutions and local redirections.
pub(super) fn invocation(s: &str) -> Cow<'_, str> {
    static SSHCTL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?x)^(?:env\s+-u\s+SSHCTL_MASTER_PASSWORD\s+)?
        ["']?(?:(?:/root|~|\$HOME|\$\{HOME\})/
        (?:\.cargo/bin|\.sshctl/bin|\.(?:codex|agents|cursor|claude)/skills/sshctl/bin)/)?
        sshctl(?:-linux-(?:amd64|arm64))?["']?(?:\s+|$)"#,
        )
        .unwrap()
    });
    static CONFIG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?x)^sshctl\s+((?:(?:--secure|--json)\s+)*)(?:-c\s+|--config(?:\s+|=))
        ["']?(?:/root|~|\$HOME|\$\{HOME\})/\.sshctl/servers\.json["']?(?:\s+|$)"#,
        )
        .unwrap()
    });
    static TOOL: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r#"(?x)^["']?(?:/root|~|\$HOME|\$\{HOME\})/\.cargo/bin/
        (cargo|rustc|rustfmt|rustup|clippy-driver)["']?(?:\s+|$)"#,
        )
        .unwrap()
    });
    // A fixed config argument selects the wrapper's own inventory. Do not
    // exempt an arbitrary assignment, path or subsequent shell operation.
    let s = s
        .strip_prefix("SSHCTL_CONFIG=/root/.sshctl/servers.json ")
        .unwrap_or(s)
        .trim_start();
    if let Some(m) = SSHCTL.find(s) {
        let name = format!("sshctl {}", &s[m.end()..]);
        return Cow::Owned(CONFIG.replace(&name, "sshctl $1").into_owned());
    }
    TOOL.replace(s, "$1 ")
}

pub(super) fn check(s: &str) -> Result<()> {
    static PRIVATE: LazyLock<Regex> = LazyLock::new(|| {
        let names = CREDENTIAL_PATHS
            .iter()
            .map(|p| regex::escape(p))
            .collect::<Vec<_>>()
            .join("|");
        Regex::new(&format!(
            r#"(?i)(?:^|[/\s"'=<>:,(])(?:{names})(?:$|[/\s"'<>:;),|&*?])"#
        ))
        .unwrap()
    });
    static LOCAL_ACCESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r#"(?ix)
        (?:^|[\s"'=:<>,(])(?:(?:/+|(?:\.\./+)+)(?:(?:\.|\.\.)/+)*root|~(?:root)?|\$(?:HOME|\{HOME\}|env:USERPROFILE)|%USERPROFILE%)(?:$|[/\s"'<>:;),|&*?])
        |(?:^|[;("'])\s*(?:cd|pushd|set-location)\s*(?:--\s*)?(?:$|[;)]|["']$)
        |(?:^|[\s"'=<(])/(?:home|Users)/?(?:$|[\s"';)])
        |(?:^|[\s"'=<(])/(?:home|Users)/[^/\s]+/\.
        |\$(?:\{)?(?:SSHCTL_CONFIG|SSHCTL_MASTER_PASSWORD|GIT_ASKPASS|SSH_ASKPASS|GITHUB_TOKEN|GITLAB_TOKEN)\b
        |\b(?:os\.path\.expanduser|expanduser)\(\s*["']~
        |\b(?:Path\.home|os\.homedir|os\.UserHomeDir)\s*\(\s*\)
        |/(?:etc/(?:shadow|gshadow|sudoers)|proc/(?:self|thread-self|\d+)/(?:environ|root|fd|mem)|run/(?:secrets|docker\.sock))\b
        |(?:^|[\s"'/])sshctl(?:\.exe)?\s+(?:(?:--[\w-]+(?:=\S+)?|(?:-c|--config)\s+\S+)\s+)*(?:add|import|init|migrate|backup|install)\b
        |(?:^|\s)git\s+(?:credential(?:-\w+)?\s+(?:fill|get|approve|reject|store|erase)|config\s+--global\b)
        "#).unwrap()
    });
    // A plain, single-quoted search pattern is data. Check every path
    // operand, including the file argument immediately after that pattern.
    static SEARCH: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:rg|[ef]?grep|git\s+grep)\s+'[^'\r\n]*'(?:\s+|$)").unwrap()
    });
    let s = SEARCH.find(s).map_or(s, |pattern| &s[pattern.end()..]);
    let path = s.replace('\\', "/");
    if PRIVATE.is_match(&path) || LOCAL_ACCESS.is_match(&path) {
        return Err(denied("local home or credential access"));
    }
    Ok(())
}

pub(in crate::server) fn environment(key: &str, value: &str) -> Result<()> {
    if key == "SSHCTL_CONFIG" && value == "/root/.sshctl/servers.json" {
        return Ok(());
    }
    check(value)
}
